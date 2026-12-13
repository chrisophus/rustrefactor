//! Maps each changed hunk to the declaration that encloses it. Ports
//! tsrefactor's `resolve.ts`.

use crate::builder::{Builder, sorted_unique};
use crate::classify::is_rust_source;
use crate::decls::{Decl, count_changed, decl_cmp, selected_by};
use crate::envelope::File;
use crate::git::{Change, LineRange, deletion_points, hunk_ranges, hunk_ranges_ignoring_space};
use crate::project::load_project;
use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast::{self, HasName};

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
        // Without these the declaration is simply not members-only.
        let significant = hunk_ranges_ignoring_space(&b.repo, &b.base, rel).ok();
        let deletions = deletion_points(&b.repo, &b.base, rel).ok();
        resolve_file(b, rel, &ranges, significant.as_deref().zip(deletions.as_deref()));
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

fn resolve_file(b: &mut Builder, rel: &str, ranges: &[LineRange], detail: Option<(&[LineRange], &[u32])>) {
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
        if let Some((significant, deletions)) = detail {
            d.changed_fields = members_only(b, &d, ranges, significant, deletions);
        }
        symbols.push(d.symbol.clone());
        b.decls.push(d);
    }
    let sorted = sorted_unique(&symbols);
    if let Some(f) = b.files.iter_mut().find(|f| f.path == rel) {
        f.symbols = sorted;
    }
}

/// The changed named fields of a struct or union whose changed lines all sit on
/// named field lines, else `None`: the header line, a tuple field, a removed
/// line or anything outside a field keeps the whole declaration a target. A
/// field line that changed only in white space is not a changed field.
fn members_only(
    b: &Builder,
    d: &Decl,
    ranges: &[LineRange],
    significant: &[LineRange],
    deletions: &[u32],
) -> Option<Vec<(String, u32)>> {
    if d.kind != "struct" && d.kind != "union" {
        return None;
    }
    if deletions.iter().any(|l| d.start <= *l && *l <= d.end) {
        return None;
    }
    let list = d.node.children().find_map(ast::RecordFieldList::cast)?;
    let lines = b.lines(&d.rel);
    let open_line = lines.line_of(list.l_curly_token()?.text_range().start().into());
    let fields: Vec<(String, u32, u32, u32)> = list
        .fields()
        .filter_map(|f| {
            let name = f.name()?;
            let r = f.syntax().text_range();
            Some((
                name.text().to_string(),
                u32::from(name.syntax().text_range().start()),
                lines.line_of(r.start().into()),
                lines.line_of(r.end().into()),
            ))
        })
        .collect();
    let on_field = |line: u32| line > open_line && fields.iter().any(|f| f.2 <= line && line <= f.3);
    let touched = |rs: &[LineRange], f: &(String, u32, u32, u32)| rs.iter().any(|r| r.start.max(f.2) <= r.end.min(f.3));
    for r in ranges {
        for line in r.start.max(d.start)..=r.end.min(d.end) {
            if !on_field(line) {
                return None;
            }
        }
    }
    Some(fields.iter().filter(|f| touched(significant, f)).map(|f| (f.0.clone(), f.1)).collect())
}
