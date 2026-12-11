//! The single rust-analyzer load. Ports tsrefactor's `project.ts`: find the
//! manifest that owns the change, load its workspace once, and answer the three
//! questions every later stage asks — what references this, what does this name
//! resolve to, and what implements this.
//!
//! Nothing in the reviewed tree is executed: build scripts are not run and no
//! proc-macro server is started. And nothing is fetched: cargo runs offline,
//! and a workspace whose dependencies are not on disk is loaded without them.

use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use ra_ap_ide::{
    Analysis, AnalysisHost, FileId, FilePosition, FindAllRefsConfig, GotoDefinitionConfig, GotoImplementationConfig,
    NavigationTarget, RaFixtureConfig, TextRange, TextSize,
};
use ra_ap_ide_db::RootDatabase;
use ra_ap_ide_db::search::ReferenceCategory;
use ra_ap_load_cargo::{LoadCargoConfig, ProcMacroServerChoice, load_workspace_at};
use ra_ap_project_model::{CargoConfig, RustLibSource};
use ra_ap_vfs::Vfs;

/// A loaded workspace and the map between its files and the work tree.
pub struct Project {
    // The host owns the database the analysis snapshot reads.
    _host: AnalysisHost,
    analysis: Analysis,
    by_rel: HashMap<String, FileId>,
    by_id: HashMap<FileId, String>,
}

/// One reference rust-analyzer resolved.
#[derive(Debug, Clone)]
pub struct Reference {
    pub file: FileId,
    pub range: TextRange,
    pub import: bool,
    pub test: bool,
}

/// A place a name resolves to.
#[derive(Debug, Clone)]
pub struct Target {
    pub file: FileId,
    pub full_range: TextRange,
    pub focus: Option<TextRange>,
}

impl From<&NavigationTarget> for Target {
    fn from(n: &NavigationTarget) -> Self {
        Self { file: n.file_id, full_range: n.full_range, focus: n.focus_range }
    }
}

impl Project {
    pub const fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    pub fn file_id(&self, rel: &str) -> Option<FileId> {
        self.by_rel.get(rel).copied()
    }

    pub fn rel_of(&self, id: FileId) -> Option<&str> {
        self.by_id.get(&id).map(String::as_str)
    }

    /// Every work-tree file the workspace loaded, sorted by path.
    pub fn rels(&self) -> Vec<String> {
        let mut v: Vec<String> = self.by_rel.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn text(&self, id: FileId) -> Option<String> {
        guard(|| self.analysis.file_text(id).ok().map(|t| t.to_string())).flatten()
    }

    /// Every reference to the item named at `offset`, imports included and
    /// marked, in no particular order.
    pub fn references(&self, file: FileId, offset: u32) -> Result<Vec<Reference>, String> {
        let cfg = FindAllRefsConfig {
            search_scope: None,
            ra_fixture: RaFixtureConfig::default(),
            exclude_imports: false,
            exclude_tests: false,
        };
        let pos = FilePosition { file_id: file, offset: TextSize::from(offset) };
        let found = guard(|| self.analysis.find_all_refs(pos, &cfg))
            .ok_or("rust-analyzer panicked")?
            .map_err(|_| "cancelled")?;
        let mut out = Vec::new();
        for result in found.into_iter().flatten() {
            for (fid, refs) in result.references {
                for (range, cat) in refs {
                    out.push(Reference {
                        file: fid,
                        range,
                        import: cat.contains(ReferenceCategory::IMPORT),
                        test: cat.contains(ReferenceCategory::TEST),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Where the name at `offset` is defined, through imports and re-exports.
    pub fn definitions(&self, file: FileId, offset: u32) -> Vec<Target> {
        let pos = FilePosition { file_id: file, offset: TextSize::from(offset) };
        let cfg = GotoDefinitionConfig { ra_fixture: RaFixtureConfig::default() };
        guard(|| self.analysis.goto_definition(pos, &cfg).ok().flatten())
            .flatten()
            .map_or_default(|ri| ri.info.iter().map(Target::from).collect())
    }

    /// The impl blocks of the type or trait named at `offset`.
    pub fn implementations(&self, file: FileId, offset: u32) -> Vec<Target> {
        let pos = FilePosition { file_id: file, offset: TextSize::from(offset) };
        let cfg = GotoImplementationConfig { filter_adjacent_derive_implementations: false };
        guard(|| self.analysis.goto_implementation(&cfg, pos).ok().flatten())
            .flatten()
            .map_or_default(|ri| ri.info.iter().map(Target::from).collect())
    }
}

/// Runs a rust-analyzer query, turning a panic inside it into `None`. A crash
/// in one query must degrade into a note, never take the envelope with it.
fn guard<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

/// The manifest nearest each changed file, walking up from it and stopping at
/// the work tree's top level.
fn nearest_manifest(repo: &Path, file: &Path) -> Option<PathBuf> {
    let mut dir = file.parent()?;
    loop {
        if dir.join("Cargo.toml").is_file() {
            return Some(dir.to_path_buf());
        }
        if dir == repo {
            return None;
        }
        dir = dir.parent()?;
        if !dir.starts_with(repo) {
            return None;
        }
    }
}

/// Loads the workspace that owns the most changed files. Returns the project,
/// if one loaded, and the notes the load produced.
pub fn load_project(repo: &str, changed: &[String]) -> (Option<Project>, Vec<String>) {
    let mut notes = Vec::new();
    let repo_path = Path::new(repo);
    let Some(manifest_dir) = choose_manifest(repo_path, changed, &mut notes) else {
        return (None, notes);
    };
    notes.extend(sysroot_note());
    let Some((db, vfs)) = load_workspace(repo_path, &manifest_dir, &mut notes) else {
        return (None, notes);
    };
    let host = AnalysisHost::with_database(db);
    let analysis = host.analysis();
    let canon_repo = std::fs::canonicalize(repo_path).unwrap_or_else(|_| repo_path.to_path_buf());
    let mut by_rel = HashMap::new();
    let mut by_id = HashMap::new();
    for (id, vpath) in vfs.iter() {
        let Some(abs) = vpath.as_path() else { continue };
        let abs = Path::new(abs.as_str());
        let Some(rel) = work_tree_rel(&canon_repo, abs).or_else(|| work_tree_rel(repo_path, abs)) else {
            continue;
        };
        by_rel.insert(rel.clone(), id);
        by_id.insert(id, rel);
    }
    (Some(Project { _host: host, analysis, by_rel, by_id }), notes)
}

/// The directory of the manifest owning the most changed files. Ties go to
/// the first path in sort order, so the choice is the same on every run.
fn choose_manifest(repo: &Path, changed: &[String], notes: &mut Vec<String>) -> Option<PathBuf> {
    let mut owners: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for rel in changed {
        if let Some(m) = nearest_manifest(repo, &repo.join(rel)) {
            *owners.entry(m).or_default() += 1;
        }
    }
    let Some(dir) = owners.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(m, _)| m.clone()) else {
        notes.push("no Cargo.toml owns the changed Rust files; their symbols were not resolved".into());
        return None;
    };
    if owners.len() > 1 {
        notes.push(format!(
            "the change spans {} Cargo manifests; resolved through {}",
            owners.len(),
            display_rel(repo, &dir.join("Cargo.toml"))
        ));
    }
    Some(dir)
}

/// Loads the workspace around a manifest, falling back to the workspace's own
/// crates alone when its dependencies cannot be loaded offline — the
/// counterpart of a project whose `node_modules` was never installed.
fn load_workspace(repo: &Path, manifest_dir: &Path, notes: &mut Vec<String>) -> Option<(RootDatabase, Vfs)> {
    let load = LoadCargoConfig {
        load_out_dirs_from_check: false,
        with_proc_macro_server: ProcMacroServerChoice::None,
        prefill_caches: false,
        num_worker_threads: 1,
        proc_macro_processes: 1,
    };
    let attempt = |no_deps: bool| {
        guard(|| load_workspace_at(manifest_dir, &cargo_config(no_deps), &load, &|_| {}))
            .unwrap_or_else(|| Err(anyhow::anyhow!("rust-analyzer panicked")))
    };
    // cargo metadata writes a Cargo.lock where none exists. The tree under
    // review is not ours to change, and a lockfile that appears after the first
    // run would change the second run's manifest.
    let locks_before = lockfiles(repo, manifest_dir);
    let first = attempt(false);
    let result = match first {
        Ok((db, vfs, _)) => Some((db, vfs)),
        Err(first) => match attempt(true) {
            Ok((db, vfs, _)) => {
                notes.push(format!(
                    "the workspace's dependencies could not be loaded offline ({}); types from dependencies were not resolved",
                    first_line(&first.to_string())
                ));
                Some((db, vfs))
            }
            Err(e) => {
                notes.push(format!("rust-analyzer could not load the workspace: {}", first_line(&e.to_string())));
                None
            }
        },
    };
    remove_new_lockfiles(repo, manifest_dir, &locks_before);
    result
}

/// The Cargo.lock files that exist between a manifest's directory and the work
/// tree's top level, where cargo looks for a workspace root.
fn lockfiles(repo: &Path, manifest_dir: &Path) -> Vec<PathBuf> {
    manifest_dir
        .ancestors()
        .take_while(|d| d.starts_with(repo))
        .map(|d| d.join("Cargo.lock"))
        .filter(|p| p.is_file())
        .collect()
}

/// Removes a Cargo.lock the load created.
fn remove_new_lockfiles(repo: &Path, manifest_dir: &Path, before: &[PathBuf]) {
    for p in lockfiles(repo, manifest_dir) {
        if !before.contains(&p) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn cargo_config(no_deps: bool) -> CargoConfig {
    let mut extra_env = ra_ap_ide_db::FxHashMap::default();
    // Never fetch: a review must not depend on the network, and the same
    // revision has to produce the same envelope.
    extra_env.insert("CARGO_NET_OFFLINE".to_string(), Some("true".to_string()));
    CargoConfig {
        sysroot: Some(RustLibSource::Discover),
        all_targets: true,
        set_test: true,
        no_deps,
        extra_env,
        ..Default::default()
    }
}

/// Explains, once, that the standard library's source is missing. Without it,
/// methods reached through std traits do not resolve, and every role that
/// depends on them thins out for a reason the envelope should state.
fn sysroot_note() -> Option<String> {
    let out = std::process::Command::new("rustc").args(["--print", "sysroot"]).output().ok()?;
    let sysroot = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sysroot.is_empty() || Path::new(&sysroot).join("lib/rustlib/src/rust/library").is_dir() {
        return None;
    }
    Some("the rust-src component is not installed (rustup component add rust-src); resolution through the standard library is incomplete".into())
}

/// The repo-relative, forward-slash form of a path inside the work tree, or
/// `None` for one outside it or in a build directory.
pub fn work_tree_rel(repo: &Path, abs: &Path) -> Option<String> {
    let r = abs.strip_prefix(repo).ok()?;
    let s = r.to_str()?.replace('\\', "/");
    if s.is_empty() || s.split('/').next() == Some("target") {
        return None;
    }
    Some(s)
}

fn display_rel(repo: &Path, p: &Path) -> String {
    work_tree_rel(repo, p).unwrap_or_else(|| p.display().to_string())
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s)
}
