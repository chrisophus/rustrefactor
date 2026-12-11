//! The type and sibling roles. Ports tsrefactor's `expandTypes.ts`.

use std::collections::{BTreeMap, HashSet};

use ra_ap_syntax::{AstNode, SyntaxNode, ast};

use crate::builder::{Builder, priority};
use crate::decls::{Decl, IMPL, TRAIT, is_function_kind, is_type_kind};
use crate::envelope::Expansion;
use crate::project::Target;

/// Caps how many other implementations one trait contributes.
const SIBLINGS_PER_TRAIT: usize = 12;

/// Caps how many types one changed declaration contributes under one route.
const TYPES_PER_DECL: usize = 8;

/// Emits the definition of each work-tree type a changed declaration names. A
/// signature the reviewer cannot resolve is a signature they have to guess at.
///
/// Rust signatures are fully annotated, so the names written in them are the
/// whole contract; tsrefactor's second walk over inferred types has nothing to
/// add here.
pub fn expand_types(b: &mut Builder) {
    let mut seen: HashSet<String> = HashSet::new();
    let decls = b.decls.clone();
    for d in &decls {
        if is_function_kind(d.kind) {
            if let Some(f) = ast::Fn::cast(d.node.clone()) {
                let sig: Vec<SyntaxNode> = [
                    f.param_list().map(|x| x.syntax().clone()),
                    f.ret_type().map(|x| x.syntax().clone()),
                    ast::HasGenericParams::generic_param_list(&f).map(|x| x.syntax().clone()),
                    ast::HasGenericParams::where_clause(&f).map(|x| x.syntax().clone()),
                ]
                .into_iter()
                .flatten()
                .collect();
                let targets = type_decls(b, d, &sig);
                emit_types(b, d, &targets, "signature", &mut seen);
                // What the body names, which a signature does not reach: a
                // change that starts constructing a different type is judged
                // against that type.
                let body: Vec<SyntaxNode> = f.body().map(|x| x.syntax().clone()).into_iter().collect();
                let targets = type_decls(b, d, &body);
                emit_types(b, d, &targets, "body", &mut seen);
            }
            continue;
        }
        if d.kind == IMPL || d.kind == TRAIT || d.kind == crate::decls::MODULE {
            // Containers: their members are declarations of their own, and the
            // header names the traits and types the sibling role already reads.
            let header = header_nodes(d);
            let targets = type_decls(b, d, &header);
            emit_types(b, d, &targets, "declared", &mut seen);
            continue;
        }
        let targets = type_decls(b, d, std::slice::from_ref(&d.node));
        emit_types(b, d, &targets, "declared", &mut seen);
    }
}

/// The parts of a container that are not its members: an impl's trait and
/// self type, a trait's supertraits and where clause.
fn header_nodes(d: &Decl) -> Vec<SyntaxNode> {
    d.node
        .children()
        .filter(|c| !ast::AssocItemList::can_cast(c.kind()) && !ast::ItemList::can_cast(c.kind()))
        .collect()
}

/// Adds the declarations of types reached by one route, once each across the
/// change, skipping the ones the change already carries.
fn emit_types(b: &mut Builder, d: &Decl, targets: &[Decl], via: &str, seen: &mut HashSet<String>) {
    let mut kept = 0;
    for t in targets {
        if seen.contains(&t.key) || b.is_changed(&t.key) || t.ancestors.iter().any(|k| b.is_changed(k)) {
            continue;
        }
        if kept >= TYPES_PER_DECL {
            b.note(format!(
                "further {via} type(s) of {} were not expanded (cap {TYPES_PER_DECL} per declaration)",
                d.scope
            ));
            return;
        }
        seen.insert(t.key.clone());
        kept += 1;
        let mut details = BTreeMap::new();
        details.insert("kind".into(), t.kind.to_string());
        details.insert("referencedBy".into(), d.scope.clone());
        details.insert("via".into(), via.to_string());
        let content = b.slice(&t.rel, t.start, t.end);
        b.add(Expansion {
            role: "type".into(),
            priority: priority::priority_for(d),
            symbol: t.symbol.clone(),
            scope: t.scope.clone(),
            file: t.rel.clone(),
            start_line: t.start,
            end_line: t.end,
            content,
            details,
        });
    }
}

/// The work-tree type declarations named inside the given nodes, in the order
/// they are named, each resolved by rust-analyzer.
fn type_decls(b: &Builder, d: &Decl, nodes: &[SyntaxNode]) -> Vec<Decl> {
    let mut out: Vec<Decl> = Vec::new();
    let Some(project) = b.project.as_ref() else { return out };
    let Some(fid) = b.file_id(&d.rel) else { return out };
    for node in nodes {
        for name in node.descendants().filter_map(ast::NameRef::cast) {
            for t in project.definitions(fid, name.syntax().text_range().start().into()) {
                let Some(target) = named_decl(b, &t) else { continue };
                if is_type_kind(target.kind) && target.key != d.key && !out.iter().any(|x| x.key == target.key) {
                    out.push(target);
                }
            }
        }
    }
    out
}

/// The declaration whose own name a target points at, and only that: a target
/// inside some other declaration is not a type the reviewer can go and read.
fn named_decl(b: &Builder, t: &Target) -> Option<Decl> {
    let focus = u32::from(t.focus?.start());
    let rel = b.rel_of(t.file)?;
    b.decls_for_rel(&rel).iter().find(|d| d.name_offset == focus).cloned()
}

/// Emits the other implementations of a trait a changed type implements, and
/// the implementations of a changed trait. It answers the question a diff
/// cannot: whether the same change is owed to the impls beside this one.
///
/// Rust's implementation is nominal, so rust-analyzer's impl search is the
/// whole answer. The sibling's content is the impl block, which is where the
/// contract is kept or broken.
pub fn expand_siblings(b: &mut Builder) {
    let mut emitted: HashSet<String> = HashSet::new();
    let mut trait_seen: HashSet<String> = HashSet::new();
    add_implementations(b, &mut emitted);
    for ty in changed_types(b) {
        let own_impls = impl_decls(b, &ty);
        let own: HashSet<&str> = own_impls.iter().map(|i| i.key.as_str()).collect();
        for imp in &own_impls {
            let Some(tr) = trait_of_impl(b, imp) else { continue };
            if !has_required_items(&tr) {
                continue;
            }
            let others: Vec<Decl> = impl_decls(b, &tr).into_iter().filter(|o| !own.contains(o.key.as_str())).collect();
            let n = add_siblings(b, &ty, &tr, &others, &mut emitted);
            if n > 0 {
                add_trait(b, &tr, &mut trait_seen);
            }
        }
    }
}

/// Emits the implementations of each trait the change edits: a changed trait
/// is a changed contract, and the reviewer's question is which impls still keep
/// it.
fn add_implementations(b: &mut Builder, emitted: &mut HashSet<String>) {
    let mut traits: Vec<Decl> = Vec::new();
    for d in &b.decls {
        let tr = if d.kind == TRAIT {
            Some(d.clone())
        } else {
            d.parent_key
                .as_ref()
                .and_then(|k| b.decls_for_rel(&d.rel).iter().find(|x| &x.key == k && x.kind == TRAIT).cloned())
        };
        if let Some(tr) = tr
            && !traits.iter().any(|t| t.key == tr.key)
        {
            traits.push(tr);
        }
    }
    for tr in traits {
        if !has_required_items(&tr) {
            continue;
        }
        let mut kept = 0;
        let mut skipped = 0;
        for imp in impl_decls(b, &tr) {
            if b.is_changed(&imp.key) || !emitted.insert(format!("{}|{}", tr.key, imp.key)) {
                continue;
            }
            if kept >= SIBLINGS_PER_TRAIT {
                skipped += 1;
                continue;
            }
            kept += 1;
            let mut details = BTreeMap::new();
            details.insert("kind".into(), "implementation".into());
            details.insert("interface".into(), tr.scope.clone());
            details.insert("implementsChanged".into(), "true".into());
            let content = b.slice(&imp.rel, imp.start, imp.end);
            b.add(Expansion {
                role: "sibling".into(),
                priority: priority::priority_for(&imp),
                symbol: imp.symbol.clone(),
                scope: imp.scope.clone(),
                file: imp.rel.clone(),
                start_line: imp.start,
                end_line: imp.end,
                content,
                details,
            });
        }
        if skipped > 0 {
            b.note(format!(
                "{skipped} further implementation(s) of {} were not expanded (cap {SIBLINGS_PER_TRAIT} per trait)",
                tr.scope
            ));
        }
    }
}

fn add_siblings(b: &mut Builder, ty: &Decl, tr: &Decl, others: &[Decl], emitted: &mut HashSet<String>) -> usize {
    let mut kept = 0;
    let mut skipped = 0;
    for other in others {
        if b.is_changed(&other.key) || !emitted.insert(format!("{}|{}", ty.key, other.key)) {
            continue;
        }
        if kept >= SIBLINGS_PER_TRAIT {
            skipped += 1;
            continue;
        }
        kept += 1;
        let mut details = BTreeMap::new();
        details.insert("kind".into(), "implementation".into());
        details.insert("interface".into(), tr.scope.clone());
        details.insert("peerOf".into(), ty.scope.clone());
        let content = b.slice(&other.rel, other.start, other.end);
        b.add(Expansion {
            role: "sibling".into(),
            priority: priority::priority_for(ty),
            symbol: other.symbol.clone(),
            scope: other.scope.clone(),
            file: other.rel.clone(),
            start_line: other.start,
            end_line: other.end,
            content,
            details,
        });
    }
    if skipped > 0 {
        b.note(format!(
            "{skipped} further implementation(s) of {} were not expanded (cap {SIBLINGS_PER_TRAIT} per trait)",
            tr.scope
        ));
    }
    kept
}

/// Emits the trait a changed type implements, once, and only when a sibling
/// was emitted under it: two impls without their trait are peers with no
/// statement of what they are peers under.
fn add_trait(b: &mut Builder, tr: &Decl, seen: &mut HashSet<String>) {
    if !seen.insert(tr.key.clone()) || b.is_changed(&tr.key) {
        return;
    }
    let mut details = BTreeMap::new();
    details.insert("kind".into(), "trait".into());
    details.insert("whyShown".into(), "the trait the changed type implements".into());
    let content = b.slice(&tr.rel, tr.start, tr.end);
    b.add(Expansion {
        role: "type".into(),
        priority: priority::priority_for(tr),
        symbol: tr.symbol.clone(),
        scope: tr.scope.clone(),
        file: tr.rel.clone(),
        start_line: tr.start,
        end_line: tr.end,
        content,
        details,
    });
}

/// The types the change touches: changed structs, enums and unions, and the
/// self types of changed impls and impl members, each resolved through
/// rust-analyzer rather than by the name written in the impl header.
fn changed_types(b: &Builder) -> Vec<Decl> {
    let mut out: Vec<Decl> = Vec::new();
    for d in &b.decls {
        let ty = match d.kind {
            "struct" | "enum" | "union" => Some(d.clone()),
            IMPL => self_type_of(b, d),
            _ => d
                .parent_key
                .as_ref()
                .and_then(|k| b.decls_for_rel(&d.rel).iter().find(|x| &x.key == k && x.kind == IMPL).cloned())
                .and_then(|imp| self_type_of(b, &imp)),
        };
        if let Some(ty) = ty
            && !out.iter().any(|x| x.key == ty.key)
        {
            out.push(ty);
        }
    }
    out
}

/// The type declaration an impl is for.
fn self_type_of(b: &Builder, imp: &Decl) -> Option<Decl> {
    let node = ast::Impl::cast(imp.node.clone())?.self_ty()?;
    resolve_type_node(b, imp, node.syntax())
}

/// The trait declaration an impl implements.
fn trait_of_impl(b: &Builder, imp: &Decl) -> Option<Decl> {
    let node = ast::Impl::cast(imp.node.clone())?.trait_()?;
    resolve_type_node(b, imp, node.syntax()).filter(|d| d.kind == TRAIT)
}

/// Resolves the last path segment of a type written in `owner`'s file.
fn resolve_type_node(b: &Builder, owner: &Decl, node: &SyntaxNode) -> Option<Decl> {
    let path = node
        .descendants()
        .filter_map(ast::Path::cast)
        .find(|p| p.syntax().parent().is_some_and(|x| ast::PathType::can_cast(x.kind())))?;
    let name = path.segment()?.name_ref()?;
    let fid = b.file_id(&owner.rel)?;
    let project = b.project.as_ref()?;
    project
        .definitions(fid, name.syntax().text_range().start().into())
        .iter()
        .find_map(|t| named_decl(b, t))
        .filter(|d| is_type_kind(d.kind))
}

/// The impl blocks rust-analyzer reports for a type or trait, sorted by scope.
fn impl_decls(b: &Builder, d: &Decl) -> Vec<Decl> {
    let Some(project) = b.project.as_ref() else { return vec![] };
    let Some(fid) = b.file_id(&d.rel) else { return vec![] };
    let mut out: Vec<Decl> = Vec::new();
    for t in project.implementations(fid, d.name_offset) {
        let Some(rel) = b.rel_of(t.file) else { continue };
        let all = b.decls_for_rel(&rel);
        let Some(imp) = all.iter().find(|x| x.kind == IMPL && x.range == t.full_range) else { continue };
        if !out.iter().any(|x| x.key == imp.key) {
            out.push(imp.clone());
        }
    }
    out.sort_by(|a, c| a.scope.cmp(&c.scope).then(a.start.cmp(&c.start)));
    out
}

/// Whether a trait has an item an implementation must provide: a `fn` without
/// a body, or a `type` or `const` without a default. A marker trait is
/// implemented by nearly anything and says nothing about its implementors —
/// gorefactor's empty-interface guard.
fn has_required_items(tr: &Decl) -> bool {
    let Some(list) = ast::Trait::cast(tr.node.clone()).and_then(|t| t.assoc_item_list()) else {
        return false;
    };
    list.assoc_items().any(|item| match item {
        ast::AssocItem::Fn(f) => f.body().is_none(),
        ast::AssocItem::TypeAlias(t) => t.ty().is_none(),
        ast::AssocItem::Const(c) => c.body().is_none(),
        ast::AssocItem::MacroCall(_) => false,
    })
}
