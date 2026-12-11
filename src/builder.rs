//! The state of one build. Every stage appends to it and nothing reads back an
//! expansion, which is what keeps the output a function of the revision alone.
//! Ports tsrefactor's `builder.ts`.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use ra_ap_ide::FileId;
use ra_ap_syntax::{AstNode, SyntaxNode, SyntaxToken, TextSize};

use crate::classify::is_test_path;
use crate::decls::{self, Decl, Lines, is_function_kind, is_test_kind};
use crate::envelope::{Expansion, File};
use crate::git::LineRange;
use crate::project::{Project, Target};

/// How far back the history role reads per span when the caller names no cap.
pub const DEFAULT_HISTORY_REVISIONS: u32 = 3;
/// How many spans of one file get their own history when the caller names no cap.
pub const DEFAULT_HISTORY_RANGES_PER_FILE: u32 = 3;

pub struct Builder {
    pub repo: String,
    pub base: String,
    pub files: Vec<File>,
    pub exps: Vec<Expansion>,
    pub notes: Vec<String>,
    /// The declarations the diff touched, sorted by position.
    pub decls: Vec<Decl>,
    pub project: Option<Project>,
    pub history_revisions: u32,
    pub history_ranges: u32,
    texts: RefCell<HashMap<String, Rc<str>>>,
    lines: RefCell<HashMap<String, Rc<Lines>>>,
    decl_cache: RefCell<HashMap<String, Rc<Vec<Decl>>>>,
    roots: RefCell<HashMap<String, SyntaxNode>>,
}

impl Builder {
    pub fn new(repo: String, base: String, revisions: Option<u32>, ranges: Option<u32>) -> Self {
        Self {
            repo,
            base,
            files: Vec::new(),
            exps: Vec::new(),
            notes: Vec::new(),
            decls: Vec::new(),
            project: None,
            history_revisions: revisions.filter(|n| *n > 0).unwrap_or(DEFAULT_HISTORY_REVISIONS),
            history_ranges: ranges.filter(|n| *n > 0).unwrap_or(DEFAULT_HISTORY_RANGES_PER_FILE),
            texts: RefCell::default(),
            lines: RefCell::default(),
            decl_cache: RefCell::default(),
            roots: RefCell::default(),
        }
    }

    pub fn file_id(&self, rel: &str) -> Option<FileId> {
        self.project.as_ref()?.file_id(rel)
    }

    pub fn rel_of(&self, id: FileId) -> Option<String> {
        self.project.as_ref()?.rel_of(id).map(str::to_string)
    }

    /// A file's text: rust-analyzer's copy when the workspace loaded it, so
    /// every offset a query returns lands in the same coordinates, else the
    /// working tree's. An unreadable file is empty, and `add` drops anything
    /// sliced from it.
    pub fn text(&self, rel: &str) -> Rc<str> {
        if let Some(t) = self.texts.borrow().get(rel) {
            return t.clone();
        }
        let from_ra = self.file_id(rel).and_then(|id| self.project.as_ref()?.text(id));
        let text: Rc<str> = from_ra
            .or_else(|| {
                std::fs::read_to_string(std::path::Path::new(&self.repo).join(rel))
                    .ok()
                    .map(|s| s.replace("\r\n", "\n"))
            })
            .unwrap_or_default()
            .into();
        self.texts.borrow_mut().insert(rel.to_string(), text.clone());
        text
    }

    pub fn lines(&self, rel: &str) -> Rc<Lines> {
        if let Some(l) = self.lines.borrow().get(rel) {
            return l.clone();
        }
        let l = Rc::new(Lines::new(&self.text(rel)));
        self.lines.borrow_mut().insert(rel.to_string(), l.clone());
        l
    }

    /// The declarations of a file, parsed once and kept.
    pub fn decls_for_rel(&self, rel: &str) -> Rc<Vec<Decl>> {
        if let Some(d) = self.decl_cache.borrow().get(rel) {
            return d.clone();
        }
        let ds = Rc::new(decls::decls_in(&self.text(rel), rel));
        self.decl_cache.borrow_mut().insert(rel.to_string(), ds.clone());
        ds
    }

    /// A file's syntax tree, parsed once and kept.
    pub fn root(&self, rel: &str) -> SyntaxNode {
        if let Some(r) = self.roots.borrow().get(rel) {
            return r.clone();
        }
        let r = decls::parse(&self.text(rel)).syntax().clone();
        self.roots.borrow_mut().insert(rel.to_string(), r.clone());
        r
    }

    /// The token starting at a byte offset of a file.
    pub fn token_at(&self, rel: &str, offset: u32) -> Option<SyntaxToken> {
        let root = self.root(rel);
        if offset >= u32::from(root.text_range().end()) {
            return None;
        }
        root.token_at_offset(TextSize::from(offset)).right_biased()
    }

    /// The innermost declaration containing a line: a method rather than its impl.
    pub fn enclosing_at(&self, rel: &str, line: u32) -> Option<Decl> {
        self.decls_for_rel(rel)
            .iter()
            .filter(|d| d.start <= line && line <= d.end)
            .min_by_key(|d| d.end - d.start)
            .cloned()
    }

    /// The outermost function containing a line: the function rather than the
    /// helper nested in it. It stops at anything that is not a function, so a
    /// method stays a method rather than widening to its impl.
    pub fn enclosing_function_at(&self, rel: &str, line: u32) -> Option<Decl> {
        let mut d = self.enclosing_at(rel, line)?;
        let all = self.decls_for_rel(rel);
        loop {
            let parent = d.parent_key.as_ref().and_then(|k| all.iter().find(|x| &x.key == k));
            match parent {
                Some(p) if is_function_kind(p.kind) => d = p.clone(),
                _ => return Some(d),
            }
        }
    }

    /// Whether a line is test code: in a test file, or inside a test function
    /// or a `#[cfg(test)]` module. Rust's unit tests live in the file they test,
    /// so the path alone misses nearly all of them.
    pub fn is_test_site(&self, rel: &str, line: u32) -> bool {
        if is_test_path(rel) {
            return true;
        }
        let Some(d) = self.enclosing_at(rel, line) else { return false };
        if is_test_kind(d.kind) {
            return true;
        }
        let all = self.decls_for_rel(rel);
        d.ancestors.iter().any(|k| all.iter().any(|x| &x.key == k && is_test_kind(x.kind)))
    }

    /// The declaration a resolved target names: the one whose name sits at the
    /// target's focus, else the one whose node is the target, else the one
    /// around it. `None` for a target outside the work tree.
    pub fn decl_at(&self, t: &Target) -> Option<Decl> {
        let rel = self.rel_of(t.file)?;
        let all = self.decls_for_rel(&rel);
        if let Some(f) = t.focus
            && let Some(d) = all.iter().find(|d| d.name_offset == u32::from(f.start()))
        {
            return Some(d.clone());
        }
        if let Some(d) = all.iter().find(|d| d.range == t.full_range) {
            return Some(d.clone());
        }
        let line = self.lines(&rel).line_of(t.full_range.start().into());
        self.enclosing_at(&rel, line)
    }

    /// Whether a declaration is one the diff touched. Identity is the key.
    pub fn is_changed(&self, key: &str) -> bool {
        self.decls.iter().any(|c| c.key == key)
    }

    /// Whether a line falls inside a declaration the diff touched.
    pub fn inside_changed(&self, rel: &str, line: u32) -> bool {
        self.decls.iter().any(|d| d.rel == rel && d.start <= line && line <= d.end)
    }

    /// Lines `start..=end` of a file, 1-based, with a trailing newline.
    pub fn slice(&self, rel: &str, start: u32, end: u32) -> String {
        let text = self.text(rel);
        if text.is_empty() || start < 1 {
            return String::new();
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let last = (end as usize).min(lines.len());
        let first = start as usize;
        if first > last {
            return String::new();
        }
        let mut s = lines[first - 1..last].join("\n");
        s.push('\n');
        s
    }

    /// Covers a file the diff reports without hunks, such as one git does not
    /// track yet.
    pub fn whole_file_range(&self, rel: &str) -> Vec<LineRange> {
        let n = self.text(rel).split('\n').count();
        if self.text(rel).is_empty() {
            return Vec::new();
        }
        vec![LineRange::new(1, u32::try_from(n).unwrap_or(u32::MAX))]
    }

    /// Records an expansion, dropping one with no content so an empty string
    /// never reaches the consumer as if it were context.
    pub fn add(&mut self, e: Expansion) {
        if e.content.trim().is_empty() {
            return;
        }
        self.exps.push(e);
    }

    pub fn note(&mut self, n: impl Into<String>) {
        self.notes.push(n.into());
    }
}

/// Drops empty and repeated strings and sorts the rest.
pub fn sorted_unique<S: AsRef<str>>(input: &[S]) -> Vec<String> {
    input
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// `sorted_unique` joined for a details value.
pub fn joined<S: AsRef<str>>(input: &[S]) -> String {
    sorted_unique(input).join(", ")
}

/// The priority hint and the caller context window, shared by every stage.
pub mod priority {
    use crate::decls::Decl;

    /// How much surrounding code a call site carries when no declaration
    /// encloses it.
    pub const CALLER_CONTEXT_LINES: u32 = 2;

    /// Scores a declaration within its role: exported outranks unexported, and
    /// a heavily rewritten declaration outranks a one-line edit.
    pub fn score(exported: bool, changed: u32) -> u32 {
        50 + if exported { 30 } else { 0 } + changed.min(20)
    }

    pub fn priority_for(d: &Decl) -> u32 {
        score(d.exported, d.changed)
    }
}
