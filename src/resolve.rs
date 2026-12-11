//! Maps each changed hunk to the declaration that encloses it. Ports
//! tsrefactor's `resolve.ts`.

use crate::builder::{Builder, sorted_unique};
use crate::classify::is_rust_source;
use crate::decls::{count_changed, decl_cmp, selected_by};
use crate::envelope::File;
use crate::git::{Change, LineRange, hunk_ranges};
use crate::project::load_project;

/// Maps each changed hunk to the declaration that encloses it. The workspace is
/// loaded once, and only when a reviewable Rust file changed.
pub fn resolve_changes(b: &mut Builder, changes: &[Change]) {
    let deleted: Vec<&str> = changes.iter().filter(|c| c.is_deleted()).map(|c| c.path.as_str()).collect();
    let targets: Vec<String> = b
        .files
        .iter()
        .filter(|f| reviewable(f) && !deleted.contains(&f.path.as_str()))
        .map(|f| f.path.clone())
        .collect();
    if targets.is_empty() {
        return;
    }
    let (project, notes) = load_project(&b.repo, &targets);
    b.project = project;
    b.notes.extend(notes);

    let mut outside = Vec::new();
    for rel in &targets {
        let mut ranges = match hunk_ranges(&b.repo, &b.base, rel) {
            Ok(r) => r,
            Err(e) => {
                b.note(format!("no diff hunks for {rel}: {e}"));
                continue;
            }
        };
        if ranges.is_empty() {
            ranges = b.whole_file_range(rel);
        }
        if b.project.is_some() && b.file_id(rel).is_none() {
            outside.push(rel.clone());
        }
        resolve_file(b, rel, &ranges);
    }
    if !outside.is_empty() {
        b.note(format!(
            "{} is outside the loaded workspace; its declarations were read from syntax alone, without resolution",
            outside.join(", ")
        ));
    }
    b.decls.sort_by(decl_cmp);
}

/// Whether a changed file is worth resolving symbols in. Machine output and
/// vendored code are listed in the manifest and read by nobody.
fn reviewable(f: &File) -> bool {
    is_rust_source(&f.path) && !f.generated && f.class != "vendored" && f.class != "generated"
}

fn resolve_file(b: &mut Builder, rel: &str, ranges: &[LineRange]) {
    if b.text(rel).is_empty() {
        b.note(format!("could not read {rel}; its symbols were not resolved"));
        return;
    }
    let mut symbols = Vec::new();
    for d in b.decls_for_rel(rel).iter() {
        if !selected_by(d, ranges) {
            continue;
        }
        let mut d = d.clone();
        d.changed = count_changed(&d, ranges);
        symbols.push(d.symbol.clone());
        b.decls.push(d);
    }
    let sorted = sorted_unique(&symbols);
    if let Some(f) = b.files.iter_mut().find(|f| f.path == rel) {
        f.symbols = sorted;
    }
}
