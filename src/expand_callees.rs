//! The callee role. Ports tsrefactor's `expandCallees.ts`.
//!
//! What the change calls is the half no caller can stand in for. A change that
//! starts returning `None` is judged by the code reading the result, a caller;
//! a change to what a handler clears, commits or invalidates is judged by what
//! that handler calls, and its callers show none of it.

use std::collections::{BTreeMap, HashMap};

use ra_ap_syntax::{AstNode, ast};

use crate::builder::{Builder, joined, priority};
use crate::decls::{Decl, is_function_kind, is_test_kind};
use crate::envelope::Expansion;

/// Caps how many callees one changed declaration contributes.
const MAX_CALLEES_PER_DECL: usize = 12;

struct Group {
    target: Decl,
    from: Vec<String>,
    priority: u32,
}

/// Emits, for every changed function, the declarations its body calls that
/// this work tree declares. A call into std or a dependency is never offered as
/// context the reviewer can go and read.
pub fn expand_callees(b: &mut Builder) {
    let mut order: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let decls = b.decls.clone();
    for d in &decls {
        // A changed test's callees are its own scaffolding: the test role
        // carries tests.
        if !is_function_kind(d.kind) || is_test_kind(d.kind) || b.is_test_site(&d.rel, d.start) {
            continue;
        }
        let mut kept = 0;
        let mut dropped = 0;
        for target in callee_decls(b, d) {
            if target.key == d.key || b.is_changed(&target.key) || b.is_test_site(&target.rel, target.start) {
                continue;
            }
            let i = if let Some(&i) = by_key.get(&target.key) {
                i
            } else {
                if kept >= MAX_CALLEES_PER_DECL {
                    dropped += 1;
                    continue;
                }
                kept += 1;
                order.push(Group { target: target.clone(), from: vec![], priority: 0 });
                by_key.insert(target.key.clone(), order.len() - 1);
                order.len() - 1
            };
            order[i].from.push(d.scope.clone());
            order[i].priority = order[i].priority.max(priority::priority_for(&target));
        }
        if dropped > 0 {
            b.note(format!(
                "{dropped} further callee(s) of {} were not expanded (cap {MAX_CALLEES_PER_DECL} per declaration)",
                d.scope
            ));
        }
    }
    for g in order {
        let mut details = BTreeMap::new();
        details.insert("kind".into(), g.target.kind.to_string());
        details.insert("calledBy".into(), joined(&g.from));
        let content = b.slice(&g.target.rel, g.target.start, g.target.end);
        b.add(Expansion {
            role: "callee".into(),
            priority: g.priority,
            symbol: g.target.symbol,
            scope: g.target.scope,
            file: g.target.rel,
            start_line: g.target.start,
            end_line: g.target.end,
            content,
            details,
        });
    }
}

/// What one declaration calls, in source order, resolved by rust-analyzer: a
/// function call's path, a method call's name, a macro invocation's path.
fn callee_decls(b: &Builder, d: &Decl) -> Vec<Decl> {
    let Some(project) = b.project.as_ref() else { return vec![] };
    let Some(fid) = b.file_id(&d.rel) else { return vec![] };
    let mut out: Vec<Decl> = Vec::new();
    for n in d.node.descendants() {
        let name = if let Some(call) = ast::MethodCallExpr::cast(n.clone()) {
            call.name_ref()
        } else if let Some(call) = ast::CallExpr::cast(n.clone()) {
            match call.expr() {
                Some(ast::Expr::PathExpr(p)) => p.path().and_then(|p| p.segment()).and_then(|s| s.name_ref()),
                _ => None,
            }
        } else if let Some(mac) = ast::MacroCall::cast(n) {
            mac.path().and_then(|p| p.segment()).and_then(|s| s.name_ref())
        } else {
            None
        };
        let Some(name) = name else { continue };
        for t in project.definitions(fid, name.syntax().text_range().start().into()) {
            let Some(target) = b.decl_at(&t) else { continue };
            if !out.iter().any(|x| x.key == target.key) {
                out.push(target);
            }
        }
    }
    out
}
