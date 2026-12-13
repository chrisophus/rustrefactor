//! The caller and test roles. Ports tsrefactor's `expandUses.ts`.
//!
//! Both come from one walk: every reference rust-analyzer resolves to a changed
//! declaration. It follows `use` paths, `pub use` re-exports, method calls
//! through `dyn Trait`, and test modules, because it resolves names rather than
//! matching text. Name matching would also find `total` in an unrelated module,
//! and a reviewer shown one wrong call site stops trusting all of them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ra_ap_syntax::{
    AstNode, SyntaxKind, SyntaxNode,
    ast::{self, HasName},
};

use crate::builder::{Builder, joined, priority};
use crate::decls::{Decl, IMPL, is_test_kind, is_type_like_kind};
use crate::envelope::Expansion;

/// One place the code reads a changed symbol.
#[derive(Debug, Clone)]
pub struct UseSite {
    pub rel: String,
    pub line: u32,
    pub col: u32,
    pub kind: &'static str,
    /// `macro` for a macro invocation, `struct-literal` for a constructor.
    pub syntax: Option<&'static str>,
    pub test: bool,
    pub target: Decl,
}

/// Emits the caller and test roles, and returns the declarations of the direct
/// callers for the second hop.
///
/// Uses of private declarations count, as in gorefactor: most signature changes
/// are to module-private functions used within their own module.
pub fn expand_uses(b: &mut Builder) -> Vec<Decl> {
    let decls = b.decls.clone();
    let sites = collect_uses_of(b, &decls, &|b, rel, line| b.inside_changed(rel, line));
    let (tests, callers): (Vec<UseSite>, Vec<UseSite>) = sites.into_iter().partition(|s| s.test);
    let direct = add_caller_sites(b, &callers);
    add_test_sites(b, &tests);
    direct
}

/// Emits the whole calling declaration, once per declaration, naming every
/// changed symbol it reaches. The outermost function, not the innermost
/// declaration: a call inside a nested helper is worth reading with the
/// function around it.
fn add_caller_sites(b: &mut Builder, sites: &[UseSite]) -> Vec<Decl> {
    struct Group {
        encl: Decl,
        calls: Vec<String>,
        kinds: Vec<String>,
        syntaxes: Vec<String>,
        lines: Vec<u32>,
        uses: Vec<String>,
        priority: u32,
    }
    let mut order: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for s in sites {
        let Some(encl) = b.enclosing_function_at(&s.rel, s.line) else {
            add_caller_window(b, s);
            continue;
        };
        let i = *by_key.entry(encl.key.clone()).or_insert_with(|| {
            order.push(Group {
                encl,
                calls: vec![],
                kinds: vec![],
                syntaxes: vec![],
                lines: vec![],
                uses: vec![],
                priority: 0,
            });
            order.len() - 1
        });
        let g = &mut order[i];
        g.calls.push(s.target.scope.clone());
        g.kinds.push(s.kind.to_string());
        if let Some(x) = s.syntax {
            g.syntaxes.push(x.to_string());
        }
        g.lines.push(s.line);
        g.uses.push(format!("{}:{}", s.line, s.kind));
        g.priority = g.priority.max(priority::priority_for(&s.target));
    }
    for g in &order {
        let mut details = BTreeMap::new();
        details.insert("kind".into(), joined(&g.kinds));
        details.insert("calls".into(), joined(&g.calls));
        details.insert("line".into(), g.lines.first().map_or_default(u32::to_string));
        details.insert("callerSymbol".into(), g.encl.scope.clone());
        details.insert("callerKind".into(), g.encl.kind.to_string());
        if !g.syntaxes.is_empty() {
            details.insert("syntax".into(), joined(&g.syntaxes));
        }
        if g.uses.len() > 1 {
            details.insert("uses".into(), joined(&g.uses));
        }
        let content = b.slice(&g.encl.rel, g.encl.start, g.encl.end);
        b.add(Expansion {
            role: "caller".into(),
            priority: g.priority,
            symbol: g.encl.symbol.clone(),
            scope: g.encl.scope.clone(),
            file: g.encl.rel.clone(),
            start_line: g.encl.start,
            end_line: g.encl.end,
            content,
            details,
        });
    }
    order.into_iter().map(|g| g.encl).collect()
}

/// The fallback for a use no declaration encloses: the window is all there is.
fn add_caller_window(b: &mut Builder, s: &UseSite) {
    let start = s.line.saturating_sub(priority::CALLER_CONTEXT_LINES).max(1);
    let end = s.line + priority::CALLER_CONTEXT_LINES;
    let mut details = BTreeMap::new();
    details.insert("kind".into(), s.kind.to_string());
    details.insert("line".into(), s.line.to_string());
    details.insert("span".into(), "window".into());
    if let Some(x) = s.syntax {
        details.insert("syntax".into(), x.to_string());
    }
    let content = b.slice(&s.rel, start, end);
    b.add(Expansion {
        role: "caller".into(),
        priority: priority::priority_for(&s.target),
        symbol: s.target.symbol.clone(),
        scope: s.target.scope.clone(),
        file: s.rel.clone(),
        start_line: start,
        end_line: end,
        content,
        details,
    });
}

/// Emits the whole test that reaches a changed symbol, once, naming every
/// changed symbol it reaches. Keyed on the test alone: gorefactor once shipped
/// one table test thirteen times, differing only in what it covered.
fn add_test_sites(b: &mut Builder, sites: &[UseSite]) {
    struct Group {
        encl: Decl,
        covers: Vec<String>,
        symbols: Vec<String>,
        priority: u32,
    }
    let mut order: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for s in sites {
        let Some(encl) = test_enclosing(b, &s.rel, s.line) else { continue };
        let i = *by_key.entry(encl.key.clone()).or_insert_with(|| {
            order.push(Group { encl, covers: vec![], symbols: vec![], priority: 0 });
            order.len() - 1
        });
        let g = &mut order[i];
        g.covers.push(s.target.scope.clone());
        g.symbols.push(s.target.symbol.clone());
        g.priority = g.priority.max(priority::priority_for(&s.target));
    }
    for g in order {
        let mut details = BTreeMap::new();
        details.insert("kind".into(), "test".into());
        details.insert("covers".into(), joined(&g.covers));
        details.insert("testFor".into(), joined(&g.symbols));
        let content = b.slice(&g.encl.rel, g.encl.start, g.encl.end);
        b.add(Expansion {
            role: "test".into(),
            priority: g.priority,
            symbol: g.encl.symbol,
            scope: g.encl.scope,
            file: g.encl.rel,
            start_line: g.encl.start,
            end_line: g.encl.end,
            content,
            details,
        });
    }
}

/// The test a use belongs to: the innermost test function around it, else the
/// innermost declaration — a helper inside a test module is grouped as itself.
pub fn test_enclosing(b: &Builder, rel: &str, line: u32) -> Option<Decl> {
    let innermost = b.enclosing_at(rel, line)?;
    if innermost.kind == crate::decls::TEST {
        return Some(innermost);
    }
    let all = b.decls_for_rel(rel);
    innermost
        .ancestors
        .iter()
        .rev()
        .find_map(|k| all.iter().find(|d| &d.key == k && d.kind == crate::decls::TEST))
        .cloned()
        .or(Some(innermost))
}

/// What the walk follows for a changed declaration: itself, or, for a type whose
/// change is members only, each changed named field as `Type.member`.
fn use_targets(d: &Decl) -> Vec<Decl> {
    let Some(fields) = &d.changed_fields else { return vec![d.clone()] };
    fields
        .iter()
        .map(|(name, offset)| {
            let mut m = d.clone();
            m.symbol = format!("{}.{name}", d.symbol);
            m.scope = format!("{}:{}", d.rel, m.symbol);
            m.name_offset = *offset;
            m
        })
        .collect()
}

type Skip<'a> = dyn Fn(&Builder, &str, u32) -> bool + 'a;

/// The walk behind both hops: every reference rust-analyzer resolves to one of
/// the given declarations, outside the code `skip` says a nearer role carries.
/// Sorted, because rust-analyzer makes no promise about order.
pub fn collect_uses_of(b: &mut Builder, targets: &[Decl], skip: &Skip<'_>) -> Vec<UseSite> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for d in targets.iter().flat_map(use_targets) {
        let d = &d;
        if d.kind == IMPL || is_test_kind(d.kind) {
            continue;
        }
        let Some(fid) = b.file_id(&d.rel) else { continue };
        let refs = match b.project.as_ref().map(|p| p.references(fid, d.name_offset)) {
            Some(Ok(r)) => r,
            Some(Err(e)) => {
                b.note(format!("references to {} were not resolved: {e}", d.scope));
                continue;
            }
            None => continue,
        };
        let mut locations: Vec<(String, u32, bool)> = Vec::new();
        let mut aliases: BTreeSet<String> = BTreeSet::new();
        for r in refs {
            let Some(rel) = b.rel_of(r.file) else { continue };
            let offset = u32::from(r.range.start());
            if r.import {
                aliases.extend(alias_at(b, &rel, offset));
                continue;
            }
            locations.push((rel, offset, r.test));
        }
        locations.extend(alias_uses(b, d, aliases));
        for (rel, offset, test) in locations {
            let Some(node) = b.token_at(&rel, offset).and_then(|t| t.parent()) else { continue };
            // A definition, not a use: the `fn get` of an impl answering a
            // changed trait method. The sibling role carries implementations.
            if node.kind() == SyntaxKind::NAME || in_use_tree(&node) {
                continue;
            }
            let lines = b.lines(&rel);
            let (line, col) = (lines.line_of(offset), lines.col_of(offset));
            if skip(b, &rel, line) {
                continue;
            }
            // Keyed on the line, not the column: a caller's content is the
            // lines around the use, so two uses on one line ship one copy.
            if !seen.insert(format!("{rel}:{line}:{}", d.scope)) {
                continue;
            }
            let (kind, syntax) = use_kind(&node, d);
            let test = test || b.is_test_site(&rel, line);
            out.push(UseSite { rel, line, col, kind, syntax, test, target: d.clone() });
        }
    }
    out.sort_by(|a, c| {
        (a.rel.as_str(), a.line, a.col, a.target.scope.as_str()).cmp(&(
            c.rel.as_str(),
            c.line,
            c.col,
            c.target.scope.as_str(),
        ))
    });
    out
}

/// The name an import introduces when it renames: `calc` for
/// `use crate::reexp::compute as calc;`.
fn alias_at(b: &Builder, rel: &str, offset: u32) -> Option<String> {
    let node = b.token_at(rel, offset)?.parent()?;
    let tree = node.ancestors().find_map(ast::UseTree::cast)?;
    let rename = tree.rename()?;
    let name = rename.name()?;
    let text = name.text().to_string();
    (text != "_").then_some(text)
}

/// Whether a node sits in a `use` item: plumbing that moves a name between
/// modules and says nothing about what the code does with it.
fn in_use_tree(node: &SyntaxNode) -> bool {
    node.ancestors().any(|n| n.kind() == SyntaxKind::USE)
}

/// The uses of a declaration reached through renamed imports.
///
/// rust-analyzer narrows a reference search by the item's name before
/// resolving, so `use crate::reexp::compute as calc; calc(x)` is never found
/// from `compute`. Candidates here come from the alias names; identity comes
/// from the resolver: a candidate counts only when its definition lands on the
/// declaration. A use tree renaming the alias again adds the new name, to a
/// fixed point.
fn alias_uses(b: &Builder, d: &Decl, mut pending: BTreeSet<String>) -> Vec<(String, u32, bool)> {
    let mut out = Vec::new();
    let Some(project) = b.project.as_ref() else { return out };
    let Some(target_file) = b.file_id(&d.rel) else { return out };
    let mut done: BTreeSet<String> = BTreeSet::new();
    while let Some(alias) = pending.pop_first() {
        if !done.insert(alias.clone()) {
            continue;
        }
        for rel in project.rels() {
            if !b.text(&rel).contains(alias.as_str()) {
                continue;
            }
            let Some(fid) = b.file_id(&rel) else { continue };
            let root = b.root(&rel);
            for name_ref in root.descendants().filter_map(ast::NameRef::cast) {
                if name_ref.text() != alias.as_str() {
                    continue;
                }
                let offset = u32::from(name_ref.syntax().text_range().start());
                let lands = project
                    .definitions(fid, offset)
                    .iter()
                    .any(|t| t.file == target_file && t.focus.is_some_and(|f| u32::from(f.start()) == d.name_offset));
                if !lands {
                    continue;
                }
                if in_use_tree(name_ref.syntax()) {
                    pending.extend(alias_at(b, &rel, offset));
                    continue;
                }
                out.push((rel.clone(), offset, false));
            }
        }
    }
    out
}

/// Labels what a reference does with the symbol it reaches: calls it — as a
/// function, a method, or a macro — or only names it.
fn use_kind(node: &SyntaxNode, target: &Decl) -> (&'static str, Option<&'static str>) {
    if let Some(parent) = node.parent()
        && let Some(call) = ast::MethodCallExpr::cast(parent)
        && call.name_ref().is_some_and(|n| n.syntax() == node)
    {
        return ("call-site", None);
    }
    // name_ref -> path segment -> path; a path that is itself the qualifier of
    // a longer path (`Config::new` seen from `Config`) only names its target.
    let Some(path) = node.parent().and_then(|seg| seg.parent()).and_then(ast::Path::cast) else {
        return ("reference-site", None);
    };
    let Some(above) = path.syntax().parent() else { return ("reference-site", None) };
    if ast::Path::can_cast(above.kind()) {
        return ("reference-site", None);
    }
    if ast::RecordExpr::can_cast(above.kind()) {
        return ("reference-site", Some("struct-literal"));
    }
    if is_type_like_kind(target.kind) {
        return ("reference-site", None);
    }
    if ast::MacroCall::can_cast(above.kind()) {
        return ("call-site", Some("macro"));
    }
    if let Some(path_expr) = ast::PathExpr::cast(above)
        && let Some(call) = path_expr.syntax().parent().and_then(ast::CallExpr::cast)
        && call.expr().is_some_and(|e| e.syntax() == path_expr.syntax())
    {
        return ("call-site", None);
    }
    ("reference-site", None)
}
