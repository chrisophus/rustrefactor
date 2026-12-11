//! The second hop. Ports tsrefactor's `expandIndirect.ts`.

use std::collections::{BTreeMap, HashMap};

use crate::builder::{Builder, joined, priority};
use crate::decls::Decl;
use crate::envelope::Expansion;
use crate::expand_uses::{UseSite, collect_uses_of, test_enclosing};

/// Caps the second hop across the whole change. The first hop is bounded by
/// how many places reach the change; the second by how many reach those, which
/// for a widely used function is most of the crate.
const MAX_INDIRECT_CALLERS: usize = 8;

/// Emits the declarations that reach a changed symbol through one of its
/// direct callers. One hop is often not where the caller's own contract is
/// decided. The consumer ranks this role last, and it is capped hard.
pub fn add_indirect_caller_sites(b: &mut Builder, direct: &[Decl]) {
    if direct.is_empty() {
        return;
    }
    let in_direct = |rel: &str, line: u32| direct.iter().any(|d| d.rel == rel && d.start <= line && line <= d.end);
    let sites = collect_uses_of(b, direct, &|b, rel, line| b.inside_changed(rel, line) || in_direct(rel, line));

    struct Group {
        encl: Decl,
        reaches: Vec<String>,
        lines: Vec<u32>,
        priority: u32,
    }
    let mut order: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut dropped = 0;
    let mut tests: Vec<UseSite> = Vec::new();
    for s in sites {
        // A test at the second hop is a test, not a caller: the one that
        // exercises what calls the change, and the one most likely to fail.
        if s.test {
            tests.push(s);
            continue;
        }
        let Some(encl) = b.enclosing_at(&s.rel, s.line) else { continue };
        if b.is_changed(&encl.key) {
            continue;
        }
        let i = if let Some(&i) = by_key.get(&encl.key) {
            i
        } else {
            if order.len() >= MAX_INDIRECT_CALLERS {
                dropped += 1;
                continue;
            }
            by_key.insert(encl.key.clone(), order.len());
            order.push(Group { encl, reaches: vec![], lines: vec![], priority: 0 });
            order.len() - 1
        };
        order[i].reaches.push(s.target.scope.clone());
        order[i].lines.push(s.line);
        order[i].priority = order[i].priority.max(priority::priority_for(&s.target));
    }
    if dropped > 0 {
        b.note(format!("{dropped} further indirect caller(s) were not expanded (cap {MAX_INDIRECT_CALLERS})"));
    }
    add_indirect_test_sites(b, &tests);
    for g in order {
        let mut details = BTreeMap::new();
        details.insert("kind".into(), g.encl.kind.to_string());
        details.insert("hop".into(), "2".into());
        details.insert("reaches".into(), joined(&g.reaches));
        details.insert("line".into(), g.lines.first().map_or_default(u32::to_string));
        let content = b.slice(&g.encl.rel, g.encl.start, g.encl.end);
        b.add(Expansion {
            role: "indirect-caller".into(),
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

/// Emits the tests that reach the change through one of its callers, under the
/// test role, with `details.hop` saying the check is not a direct one.
fn add_indirect_test_sites(b: &mut Builder, sites: &[UseSite]) {
    struct Group {
        encl: Decl,
        reaches: Vec<String>,
        priority: u32,
    }
    let mut order: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    // A test the direct walk already carries is not sent again as a second
    // hop: it reaches the change directly, which is the stronger statement.
    // Matched by where the test sits, never by its name, the identity rule
    // every other stage follows.
    let direct: Vec<(String, u32, u32)> =
        b.exps.iter().filter(|e| e.role == "test").map(|e| (e.file.clone(), e.start_line, e.end_line)).collect();
    for s in sites {
        let Some(encl) = test_enclosing(b, &s.rel, s.line) else { continue };
        if b.is_changed(&encl.key) || direct.contains(&(encl.rel.clone(), encl.start, encl.end)) {
            continue;
        }
        let i = if let Some(&i) = by_key.get(&encl.key) {
            i
        } else {
            if order.len() >= MAX_INDIRECT_CALLERS {
                continue;
            }
            by_key.insert(encl.key.clone(), order.len());
            order.push(Group { encl, reaches: vec![], priority: 0 });
            order.len() - 1
        };
        order[i].reaches.push(s.target.scope.clone());
        order[i].priority = order[i].priority.max(priority::priority_for(&s.target));
    }
    for g in order {
        let mut details = BTreeMap::new();
        details.insert("kind".into(), "test".into());
        details.insert("hop".into(), "2".into());
        details.insert("reaches".into(), joined(&g.reaches));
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
