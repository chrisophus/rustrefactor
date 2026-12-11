//! Produces the context envelope for a change: the manifest of changed files,
//! the declarations the diff touched, and the code around them that a reviewer
//! needs and the diff does not carry. Ports tsrefactor's `build.ts`
//! (gorefactor's `changectx.go`).
//!
//! Expansions leave here whole. The consumer cuts them against its own token
//! ceiling, so trimming to a budget here would throw away context it may have
//! had room for.

use crate::builder::{Builder, sorted_unique};
use crate::classify::classify;
use crate::envelope::{Envelope, File, PROVIDER_LANGUAGE, PROVIDER_NAME, Provider, SCHEMA_VERSION};
use crate::expand::expand;
use crate::git::{Change, changed_files, merge_base, repo_root};
use crate::prompt::PROMPT_FRAGMENT;
use crate::resolve::resolve_changes;

/// Selects the change to describe.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Any directory inside the work tree. Paths are reported relative to the
    /// tree's top level.
    pub root: Option<String>,
    /// The ref the change is measured against; its merge base with HEAD becomes
    /// the envelope's base.
    pub base_ref: String,
    pub version: String,
    /// How far back the history and removal roles read per span. How much
    /// history is worth reading is a property of the repository, not of this
    /// program, so it is an option rather than a constant.
    pub history_revisions: Option<u32>,
    /// How many spans of one file get their own history.
    pub history_ranges_per_file: Option<u32>,
}

/// The envelope for the change between the merge base of `opts.base_ref` and
/// the working tree. Only three failures abort it — locating the work tree,
/// resolving the merge base, listing the changed files — and every later stage
/// degrades into notes instead.
///
/// # Errors
/// One of the three aborts, with git's diagnosis.
pub fn build(opts: &Options) -> Result<Envelope, String> {
    let root = opts.root.as_deref().filter(|r| !r.is_empty()).unwrap_or(".");
    let repo = repo_root(root).map_err(|e| format!("locate the work tree at {root}: {e}"))?;
    let repo = std::fs::canonicalize(&repo).map_or(repo, |p| p.to_string_lossy().into_owned());
    let base =
        merge_base(&repo, &opts.base_ref).map_err(|e| format!("resolve the merge base with {}: {e}", opts.base_ref))?;
    let changes = changed_files(&repo, &base).map_err(|e| format!("list the files changed since {base}: {e}"))?;

    let mut b = Builder::new(repo, base.clone(), opts.history_revisions, opts.history_ranges_per_file);
    manifest(&mut b, &changes);
    resolve_changes(&mut b, &changes);
    expand(&mut b);

    Ok(Envelope {
        schema_version: SCHEMA_VERSION,
        provider: Provider {
            name: PROVIDER_NAME.into(),
            version: opts.version.clone(),
            language: PROVIDER_LANGUAGE.into(),
        },
        base_sha: base,
        files: b.files,
        expansions: b.exps,
        prompt_fragment: PROMPT_FRAGMENT.into(),
        notes: sorted_unique(&b.notes),
    })
}

/// Classifies every changed path.
fn manifest(b: &mut Builder, changes: &[Change]) {
    for c in changes {
        let (class, generated) = classify(&b.repo, c);
        b.files.push(File { path: c.path.clone(), class: class.into(), generated, symbols: Vec::new() });
    }
}
