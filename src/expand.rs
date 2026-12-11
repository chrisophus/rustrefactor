//! Fills the envelope with the code around the change, in the order the
//! consumer ranks the roles. Ports tsrefactor's `expand.ts`.

use std::collections::{BTreeMap, HashSet};

use crate::builder::{Builder, priority};
use crate::decls::Decl;
use crate::envelope::{Expansion, ROLES, role_rank};
use crate::expand_callees::expand_callees;
use crate::expand_indirect::add_indirect_caller_sites;
use crate::expand_types::{expand_siblings, expand_types};
use crate::expand_uses::expand_uses;
use crate::git::{HunkSide, LineRange, hunk_sides, log_line_history, removed_ranges};

/// Orders a deleted span's history within the removal role, above
/// `priority_for`'s 50..100 band, where gorefactor set it.
const REMOVED_HISTORY_PRIORITY: u32 = 120;

/// Runs every stage. History is driven from the manifest rather than from
/// declarations: a change that only deletes files resolves to no declaration,
/// and that is exactly where history earns its place.
pub fn expand(b: &mut Builder) {
    if !b.decls.is_empty() {
        expand_enclosing(b);
        if b.project.is_some() {
            let direct = expand_uses(b);
            add_indirect_caller_sites(b, &direct);
            expand_callees(b);
            expand_types(b);
            expand_siblings(b);
        }
    }
    expand_history(b);
    note_empty_roles(b);
    sort_expansions(&mut b.exps);
}

/// Emits the recent history of the changed line spans. The span is asked for
/// in base coordinates and reported in working-tree ones.
fn expand_history(b: &mut Builder) {
    let paths: Vec<String> = b.files.iter().map(|f| f.path.clone()).collect();
    for path in paths {
        let sides = match hunk_sides(&b.repo, &b.base, &path) {
            Ok(s) => s,
            Err(e) => {
                b.note(format!("no history for {path}: {e}"));
                continue;
            }
        };
        let (kept, dropped) = ranked_sides(&sides, b.history_ranges as usize);
        if dropped > 0 {
            b.note(format!(
                "{dropped} further changed span(s) of {path} were not traced (cap {} per file)",
                b.history_ranges
            ));
        }
        for s in kept {
            let Ok(out) = log_line_history(&b.repo, &b.base, &path, s.base, b.history_revisions) else { continue };
            if out.trim().is_empty() {
                continue;
            }
            let (d, prio) = history_context(b, &path, s.head);
            let mut details = BTreeMap::new();
            details.insert("kind".into(), "line-history".into());
            details.insert("lines".into(), format!("{}-{}", s.head.start, s.head.end));
            details.insert("baseLines".into(), format!("{}-{}", s.base.start, s.base.end));
            details.insert("revisions".into(), b.history_revisions.to_string());
            let (symbol, scope) = d.map_or_default(|d| (d.symbol, d.scope));
            b.add(Expansion {
                role: "history".into(),
                priority: prio,
                symbol,
                scope,
                file: path.clone(),
                start_line: s.head.start,
                end_line: s.head.end,
                content: out,
                details,
            });
        }
        expand_removed_history(b, &path);
    }
}

/// Traces the lines this change deletes, against the base revision, the only
/// one where those line numbers mean anything. A guard added on purpose reads
/// exactly like a tidy simplification once it is gone.
fn expand_removed_history(b: &mut Builder, path: &str) {
    let Ok(all) = removed_ranges(&b.repo, &b.base, path) else { return };
    let (ranges, dropped) = ranked_ranges(&all, b.history_ranges as usize);
    if dropped > 0 {
        b.note(format!(
            "{dropped} further removed span(s) of {path} were not traced (cap {} per file)",
            b.history_ranges
        ));
    }
    for r in ranges {
        let Ok(out) = log_line_history(&b.repo, &b.base, path, r, b.history_revisions) else { continue };
        if out.trim().is_empty() {
            continue;
        }
        let mut details = BTreeMap::new();
        details.insert("kind".into(), "removed-line-history".into());
        details.insert("lines".into(), format!("{}-{} at the base revision", r.start, r.end));
        details.insert("revisions".into(), b.history_revisions.to_string());
        b.add(Expansion {
            role: "removal".into(),
            priority: REMOVED_HISTORY_PRIORITY,
            file: path.to_string(),
            start_line: r.start,
            end_line: r.end,
            content: out,
            details,
            ..Default::default()
        });
    }
}

/// Applies the per-file cap to changed spans, keeping the longest — span length
/// is the proxy for substance — and returns how many were dropped.
pub fn ranked_ranges(ranges: &[LineRange], limit: usize) -> (Vec<LineRange>, usize) {
    if ranges.len() <= limit {
        return (ranges.to_vec(), 0);
    }
    let mut ranked = ranges.to_vec();
    ranked.sort_by(|a, c| c.extent().cmp(&a.extent()).then(a.start.cmp(&c.start)));
    let mut kept: Vec<LineRange> = ranked.into_iter().take(limit).collect();
    kept.sort_by_key(|r| r.start);
    (kept, ranges.len() - limit)
}

/// The same cap over paired hunk halves, ranked on the working-tree span.
fn ranked_sides(sides: &[HunkSide], limit: usize) -> (Vec<HunkSide>, usize) {
    if sides.len() <= limit {
        return (sides.to_vec(), 0);
    }
    let mut ranked = sides.to_vec();
    ranked.sort_by(|a, c| c.head.extent().cmp(&a.head.extent()).then(a.head.start.cmp(&c.head.start)));
    let mut kept: Vec<HunkSide> = ranked.into_iter().take(limit).collect();
    kept.sort_by_key(|s| s.head.start);
    (kept, sides.len() - limit)
}

/// The changed declaration a history span belongs to, and its priority. A span
/// covering more than one belongs to none of them and is scored from all; a
/// declaration and the changed declarations nested in it count as one.
fn history_context(b: &Builder, rel: &str, r: LineRange) -> (Option<Decl>, u32) {
    let covered: Vec<&Decl> = b.decls.iter().filter(|d| d.rel == rel && d.start <= r.end && r.start <= d.end).collect();
    let keys: HashSet<&str> = covered.iter().map(|d| d.key.as_str()).collect();
    let outer: Vec<&Decl> =
        covered.into_iter().filter(|d| d.ancestors.iter().all(|k| !keys.contains(k.as_str()))).collect();
    match outer.as_slice() {
        [] => (None, 0),
        [one] => (Some((*one).clone()), priority::priority_for(one)),
        many => (None, priority::score(many.iter().any(|d| d.exported), many.iter().map(|d| d.changed).sum())),
    }
}

/// Emits the whole declaration each changed hunk sits inside. A declaration
/// inside another changed declaration is not emitted again.
fn expand_enclosing(b: &mut Builder) {
    let changed: HashSet<String> = b.decls.iter().map(|d| d.key.clone()).collect();
    let decls = b.decls.clone();
    for d in decls {
        if d.ancestors.iter().any(|k| changed.contains(k)) {
            continue;
        }
        let content = b.slice(&d.rel, d.start, d.end);
        b.add(Expansion {
            role: "enclosing".into(),
            priority: priority::priority_for(&d),
            symbol: d.symbol.clone(),
            scope: d.scope.clone(),
            file: d.rel.clone(),
            start_line: d.start,
            end_line: d.end,
            content,
            details: decl_details(&d),
        });
    }
}

/// The Rust-shaped half of an expansion, rendered generically by the consumer.
pub fn decl_details(d: &Decl) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("kind".into(), d.kind.to_string());
    m.insert("exported".into(), d.exported.to_string());
    m.insert("changedLines".into(), d.changed.to_string());
    if let Some(c) = &d.container {
        m.insert("container".into(), c.clone());
    }
    m
}

/// Records why a role produced nothing. An absent role is otherwise
/// indistinguishable from a stage that crashed.
fn note_empty_roles(b: &mut Builder) {
    let present: HashSet<&str> = b.exps.iter().map(|e| e.role.as_str()).collect();
    let missing: Vec<&str> = ROLES.iter().copied().filter(|r| !present.contains(r)).collect();
    for role in missing {
        let reason = empty_role_reason(b, role);
        b.note(format!("no {role} expansions: {reason}"));
    }
}

fn empty_role_reason(b: &Builder, role: &str) -> &'static str {
    if b.decls.is_empty() && role != "history" && role != "removal" {
        return "the change resolved to no Rust declaration";
    }
    if b.project.is_none() && !matches!(role, "enclosing" | "history" | "removal") {
        return "no workspace was loaded, so no symbol was resolved";
    }
    match role {
        "enclosing" => "the changed declarations had no readable content in the working tree",
        "caller" => "nothing outside the change references a changed symbol",
        "callee" => "the changed declarations call nothing this work tree declares outside the change",
        "indirect-caller" => "nothing reaches a changed symbol through a second declaration",
        "test" => "no test outside the change reaches a changed symbol",
        "type" => "the changed declarations name no type declared outside the change",
        "sibling" => {
            "no changed type implements a trait declared in this work tree, and no changed trait has implementations"
        }
        "removal" => "the change deletes no line git has history for",
        "history" => "git reported no history for the changed spans",
        _ => "the stage produced nothing",
    }
}

/// Puts the output in the order the consumer ranks it: role, then priority,
/// then position. The last keys exist only to break ties the same way twice.
fn sort_expansions(exps: &mut [Expansion]) {
    exps.sort_by(|a, c| {
        role_rank(&a.role)
            .0
            .cmp(&role_rank(&c.role).0)
            .then(c.priority.cmp(&a.priority))
            .then_with(|| a.file.cmp(&c.file))
            .then(a.start_line.cmp(&c.start_line))
            .then_with(|| a.symbol.cmp(&c.symbol))
            .then_with(|| a.content.cmp(&c.content))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranked_ranges_keeps_the_longest_in_position_order() {
        let rs = [LineRange::new(1, 1), LineRange::new(5, 9), LineRange::new(20, 22), LineRange::new(30, 30)];
        let (kept, dropped) = ranked_ranges(&rs, 2);
        assert_eq!(kept, vec![LineRange::new(5, 9), LineRange::new(20, 22)]);
        assert_eq!(dropped, 2);
    }
}
