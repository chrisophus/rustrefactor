//! Throwaway git repositories for the end-to-end tests: a base commit, then a
//! change in the working tree, then the envelope for it.

#![allow(dead_code)] // each test binary uses a different subset

use std::path::Path;
use std::process::Command;

use rustrefactor::changectx::{Options, build};
use rustrefactor::envelope::{Envelope, Expansion};

pub struct Fixture {
    pub dir: tempfile::TempDir,
}

/// A small library crate with every shape the roles need: a function reached
/// only through a renamed re-export, a trait with two implementations called
/// through `dyn`, a type named in signatures, and a test module.
pub const LIB_CRATE: &[(&str, &str)] = &[
    ("Cargo.toml", "[package]\nname = \"fx\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    (
        "src/lib.rs",
        r"pub mod config;
pub mod store;
mod reexp;

pub use reexp::compute as calc;

/// Runs it.
pub fn run(c: &config::Config) -> u32 {
    let s = store::MemStore::default();
    calc(c) + store::total(&s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_works() {
        let c = config::Config { limit: 3 };
        assert_eq!(run(&c), 3);
    }
}
",
    ),
    ("src/config.rs", "pub type Limit = u32;\n\npub struct Config {\n    pub limit: Limit,\n}\n"),
    ("src/reexp.rs", "use crate::config::Config;\n\npub fn compute(c: &Config) -> u32 {\n    c.limit\n}\n"),
    (
        "src/store.rs",
        r#"pub trait Store {
    fn get(&self, k: &str) -> Option<u32>;
    fn name(&self) -> &str { "store" }
}

#[derive(Default)]
pub struct MemStore;

impl Store for MemStore {
    fn get(&self, _k: &str) -> Option<u32> { Some(0) }
}

pub struct DiskStore;

impl Store for DiskStore {
    fn get(&self, _k: &str) -> Option<u32> { None }
}

pub fn total(s: &dyn Store) -> u32 {
    s.get("a").unwrap_or(0)
}
"#,
    ),
];

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

impl Fixture {
    /// A repository whose first commit holds `files`.
    pub fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        git(dir.path(), &["init", "-q", "-b", "main"]);
        let f = Self { dir };
        for (p, c) in files {
            f.write(p, c);
        }
        f.commit("base");
        f
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn write(&self, rel: &str, content: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, content).expect("write");
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path().join(rel)).expect("read")
    }

    /// Replaces exactly one occurrence of `from` in a file.
    pub fn edit(&self, rel: &str, from: &str, to: &str) {
        let s = self.read(rel);
        assert_eq!(s.matches(from).count(), 1, "{from:?} must occur once in {rel}");
        self.write(rel, &s.replacen(from, to, 1));
    }

    pub fn remove(&self, rel: &str) {
        std::fs::remove_file(self.path().join(rel)).expect("remove");
    }

    pub fn commit(&self, msg: &str) {
        git(self.path(), &["add", "-A"]);
        git(self.path(), &["commit", "-q", "-m", msg]);
    }

    pub fn envelope(&self) -> Envelope {
        build(&Options {
            root: Some(self.path().to_string_lossy().into_owned()),
            base_ref: "HEAD".into(),
            version: "test".into(),
            ..Default::default()
        })
        .expect("build")
    }
}

/// The expansions of one role.
pub fn role<'a>(env: &'a Envelope, role: &str) -> Vec<&'a Expansion> {
    env.expansions.iter().filter(|e| e.role == role).collect()
}

/// The scopes of one role, in envelope order.
pub fn scopes(env: &Envelope, r: &str) -> Vec<String> {
    role(env, r).iter().map(|e| e.scope.clone()).collect()
}

/// The single expansion of a role with a scope, failing with the envelope's
/// view of that role when there is not exactly one.
pub fn one<'a>(env: &'a Envelope, r: &str, scope: &str) -> &'a Expansion {
    let found: Vec<&Expansion> = role(env, r).into_iter().filter(|e| e.scope == scope).collect();
    assert_eq!(found.len(), 1, "want one {r} {scope}; {r} has {:?}\nnotes: {:#?}", scopes(env, r), env.notes);
    found[0]
}

pub fn detail<'a>(e: &'a Expansion, k: &str) -> &'a str {
    e.details.get(k).map_or("", String::as_str)
}
