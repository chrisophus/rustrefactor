//! What a declaration is, and how a file's text maps onto declarations. Pure
//! syntax, from rust-analyzer's own parser: this module knows nothing about a
//! build or a workspace. Ports tsrefactor's `decls.ts`.
//!
//! A declaration's identity is the position of the name it declares, never the
//! name as a string: two modules may both declare `total`, and only a position
//! ties a symbol found one way to a declaration found another.

use ra_ap_syntax::{
    AstNode, Edition, SourceFile, SyntaxNode, TextRange,
    ast::{self, HasAttrs, HasModuleItem, HasName, HasVisibility},
};

use crate::git::LineRange;

/// One declaration: an item at the top level or in an inline module, a member
/// of an impl or trait, or a `fn` item nested in a function body.
#[derive(Debug, Clone)]
pub struct Decl {
    /// Repo-relative path of the file it lives in.
    pub rel: String,
    /// Name; `Type::member` for an impl or trait member; `mod::item` inside an
    /// inline module; `impl Type` / `impl Trait for Type` for an impl block.
    pub symbol: String,
    /// File-qualified symbol, opaque to the consumer.
    pub scope: String,
    pub kind: &'static str,
    /// The impl, trait, module or function a member belongs to.
    pub container: Option<String>,
    /// Key of the declaration directly containing this one.
    pub parent_key: Option<String>,
    /// Keys of every declaration containing this one, outermost first.
    pub ancestors: Vec<String>,
    /// First line (attached comments and attributes included), 1-based.
    pub start: u32,
    /// Last line, 1-based inclusive.
    pub end: u32,
    pub exported: bool,
    /// How many of its lines the diff touched.
    pub changed: u32,
    /// `rel:offset` of the declared name: the identity used across stages.
    pub key: String,
    /// Byte offset of the declared name, where references are resolved from.
    pub name_offset: u32,
    /// Byte range of the whole node.
    pub range: TextRange,
    pub node: SyntaxNode,
    /// For a container (impl, trait, module, function), the spans of the
    /// declarations directly inside it.
    pub members: Vec<LineRange>,
    /// Set for a struct or union whose changed lines all sit on named field
    /// lines: the changed fields as `(name, name offset)`. The uses walk follows
    /// these, not the type's name.
    pub changed_fields: Option<Vec<(String, u32)>>,
}

pub const FUNCTION: &str = "function";
pub const METHOD: &str = "method";
pub const IMPL: &str = "impl";
pub const TRAIT: &str = "trait";
pub const MODULE: &str = "module";
pub const TEST: &str = "test";
pub const TEST_MODULE: &str = "test module";

/// The declarations that hold a body worth walking into, and the ones a caller
/// expansion walks back out to.
pub fn is_function_kind(kind: &str) -> bool {
    kind == FUNCTION || kind == METHOD
}

/// The declarations that name a type a signature can mention.
pub fn is_type_kind(kind: &str) -> bool {
    matches!(kind, "struct" | "enum" | "union" | "trait" | "type")
}

/// Kinds that are never called: a use of one is always a reference site.
pub fn is_type_like_kind(kind: &str) -> bool {
    is_type_kind(kind) || kind == MODULE
}

/// Kinds that are test code.
pub fn is_test_kind(kind: &str) -> bool {
    kind == TEST || kind == TEST_MODULE
}

/// Maps byte offsets to 1-based line numbers.
#[derive(Debug, Clone)]
pub struct Lines {
    starts: Vec<u32>,
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
            }
        }
        Self { starts }
    }

    pub fn line_of(&self, offset: u32) -> u32 {
        u32::try_from(self.starts.partition_point(|&s| s <= offset)).unwrap_or(u32::MAX)
    }

    pub fn col_of(&self, offset: u32) -> u32 {
        let line = self.line_of(offset) as usize;
        offset - self.starts[line - 1] + 1
    }
}

struct Ctx<'a> {
    rel: &'a str,
    lines: Lines,
}

/// Where a declaration sits: the symbol prefix of its module, and the
/// declaration directly containing it.
struct Parent<'a> {
    prefix: String,
    decl: Option<&'a Decl>,
}

impl Ctx<'_> {
    #[allow(clippy::too_many_arguments)]
    fn make(
        &self,
        node: &SyntaxNode,
        symbol: String,
        name_offset: u32,
        kind: &'static str,
        exported: bool,
        parent: Option<&Decl>,
    ) -> Decl {
        let range = node.text_range();
        Decl {
            rel: self.rel.to_string(),
            scope: format!("{}:{symbol}", self.rel),
            symbol,
            kind,
            container: parent.map(|p| p.symbol.clone()),
            parent_key: parent.map(|p| p.key.clone()),
            ancestors: parent.map_or_default(|p| {
                let mut a = p.ancestors.clone();
                a.push(p.key.clone());
                a
            }),
            start: self.lines.line_of(range.start().into()),
            end: self.lines.line_of(range.end().into()),
            exported,
            changed: 0,
            key: format!("{}:{name_offset}", self.rel),
            name_offset,
            range,
            node: node.clone(),
            members: Vec::new(),
            changed_fields: None,
        }
    }
}

/// Parses a file's text into a syntax tree.
pub fn parse(text: &str) -> SourceFile {
    SourceFile::parse(text, Edition::CURRENT).tree()
}

/// Every declaration in the file, outer before inner. Containers come before
/// their members, so a stage walking the list sees an impl before its methods.
pub fn decls_in(text: &str, rel: &str) -> Vec<Decl> {
    let ctx = Ctx { rel, lines: Lines::new(text) };
    let file = parse(text);
    let mut out = Vec::new();
    items(&ctx, file.items(), &Parent { prefix: String::new(), decl: None }, false, &mut out);
    out
}

/// Records the declarations a list of items makes, recursing into inline
/// modules, impls and traits. `in_test` is true inside a `#[cfg(test)]` module.
fn items(
    ctx: &Ctx<'_>,
    list: impl Iterator<Item = ast::Item>,
    parent: &Parent<'_>,
    in_test: bool,
    out: &mut Vec<Decl>,
) {
    for item in list {
        match item {
            ast::Item::Impl(imp) => impl_decls(ctx, &imp, parent, out),
            ast::Item::Trait(tr) => trait_decls(ctx, &tr, parent, out),
            ast::Item::Module(m) => module_decls(ctx, &m, parent, in_test, out),
            ast::Item::Fn(f) => fn_decl(ctx, &f, parent, in_test, out),
            other => {
                if let Some((name, kind)) = simple_item(&other) {
                    let d = ctx.make(
                        other.syntax(),
                        format!("{}{}", parent.prefix, name.text()),
                        name.syntax().text_range().start().into(),
                        kind,
                        is_pub(other.syntax()),
                        parent.decl,
                    );
                    out.push(d);
                }
            }
        }
    }
}

/// The name and kind of an item that has no members of its own.
fn simple_item(item: &ast::Item) -> Option<(ast::Name, &'static str)> {
    match item {
        ast::Item::Struct(x) => Some((x.name()?, "struct")),
        ast::Item::Enum(x) => Some((x.name()?, "enum")),
        ast::Item::Union(x) => Some((x.name()?, "union")),
        ast::Item::TypeAlias(x) => Some((x.name()?, "type")),
        ast::Item::Const(x) => Some((x.name()?, "const")),
        ast::Item::Static(x) => Some((x.name()?, "static")),
        ast::Item::MacroRules(x) => Some((x.name()?, "macro")),
        ast::Item::MacroDef(x) => Some((x.name()?, "macro")),
        _ => None,
    }
}

fn fn_decl(ctx: &Ctx<'_>, f: &ast::Fn, parent: &Parent<'_>, in_test: bool, out: &mut Vec<Decl>) {
    let Some(name) = f.name() else { return };
    let test = is_test_fn(f);
    let kind = if test { TEST } else { FUNCTION };
    let exported = !test && !in_test && is_pub(f.syntax());
    let d = ctx.make(
        f.syntax(),
        format!("{}{}", parent.prefix, name.text()),
        name.syntax().text_range().start().into(),
        kind,
        exported,
        parent.decl,
    );
    push_with_nested(ctx, d, out);
}

/// Pushes a declaration and, when it is a function, the `fn` items declared in
/// its body: helpers that are never declarations at the top level and so could
/// never be named, changed, or reached. They are its members, which keeps a
/// change inside one from also selecting the function around it.
fn push_with_nested(ctx: &Ctx<'_>, mut d: Decl, out: &mut Vec<Decl>) {
    let mut nested = Vec::new();
    if is_function_kind(d.kind) || d.kind == TEST {
        let body = ast::Fn::cast(d.node.clone()).and_then(|f| f.body());
        if let Some(body) = body {
            for inner in body.syntax().descendants().filter_map(ast::Fn::cast) {
                let Some(name) = inner.name() else { continue };
                nested.push(ctx.make(
                    inner.syntax(),
                    format!("{}::{}", d.symbol, name.text()),
                    name.syntax().text_range().start().into(),
                    FUNCTION,
                    false,
                    Some(&d),
                ));
            }
        }
    }
    d.members = nested.iter().map(|n| LineRange::new(n.start, n.end)).collect();
    out.push(d);
    out.extend(nested);
}

/// An impl block is a container, like a class: the block itself, then one
/// member per associated item, named `Type::item`.
fn impl_decls(ctx: &Ctx<'_>, imp: &ast::Impl, parent: &Parent<'_>, out: &mut Vec<Decl>) {
    let Some(self_ty) = imp.self_ty() else { return };
    let self_name = squash(&self_ty.syntax().text().to_string());
    let trait_name = imp.trait_().map(|t| squash(&t.syntax().text().to_string()));
    let symbol = match &trait_name {
        Some(t) => format!("{}impl {t} for {self_name}", parent.prefix),
        None => format!("{}impl {self_name}", parent.prefix),
    };
    let exported = trait_name.is_some() || is_pub(imp.syntax());
    let mut block =
        ctx.make(imp.syntax(), symbol, self_ty.syntax().text_range().start().into(), IMPL, exported, parent.decl);
    let member_prefix = format!("{}{}::", parent.prefix, base_type_name(&self_name));
    let in_trait_impl = trait_name.is_some();
    let members = assoc_decls(ctx, imp.assoc_item_list(), &member_prefix, &block, |n| in_trait_impl || is_pub(n));
    block.members = members
        .iter()
        .filter(|m| m.parent_key.as_ref() == Some(&block.key))
        .map(|m| LineRange::new(m.start, m.end))
        .collect();
    out.push(block);
    out.extend(members);
}

/// A trait is a container too: its members are `Trait::item`, as public as the
/// trait.
fn trait_decls(ctx: &Ctx<'_>, tr: &ast::Trait, parent: &Parent<'_>, out: &mut Vec<Decl>) {
    let Some(name) = tr.name() else { return };
    let exported = is_pub(tr.syntax());
    let mut block = ctx.make(
        tr.syntax(),
        format!("{}{}", parent.prefix, name.text()),
        name.syntax().text_range().start().into(),
        TRAIT,
        exported,
        parent.decl,
    );
    let member_prefix = format!("{}{}::", parent.prefix, name.text());
    let members = assoc_decls(ctx, tr.assoc_item_list(), &member_prefix, &block, |_| exported);
    block.members = members
        .iter()
        .filter(|m| m.parent_key.as_ref() == Some(&block.key))
        .map(|m| LineRange::new(m.start, m.end))
        .collect();
    out.push(block);
    out.extend(members);
}

fn assoc_decls(
    ctx: &Ctx<'_>,
    list: Option<ast::AssocItemList>,
    prefix: &str,
    block: &Decl,
    exported: impl Fn(&SyntaxNode) -> bool,
) -> Vec<Decl> {
    let mut out = Vec::new();
    let Some(list) = list else { return out };
    for item in list.assoc_items() {
        let (name, kind) = match &item {
            ast::AssocItem::Fn(f) => (f.name(), METHOD),
            ast::AssocItem::Const(c) => (c.name(), "const"),
            ast::AssocItem::TypeAlias(t) => (t.name(), "type"),
            ast::AssocItem::MacroCall(_) => (None, ""),
        };
        let Some(name) = name else { continue };
        let d = ctx.make(
            item.syntax(),
            format!("{prefix}{}", name.text()),
            name.syntax().text_range().start().into(),
            kind,
            exported(item.syntax()),
            Some(block),
        );
        push_with_nested(ctx, d, &mut out);
    }
    out
}

/// An inline module is a container whose items are named `mod::item`. One
/// marked `#[cfg(test)]` is a test module, Rust's counterpart of a describe
/// block: everything in it is test code.
fn module_decls(ctx: &Ctx<'_>, m: &ast::Module, parent: &Parent<'_>, in_test: bool, out: &mut Vec<Decl>) {
    let Some(name) = m.name() else { return };
    let Some(list) = m.item_list() else {
        // `mod foo;` declares a file, which is reviewed as its own file.
        return;
    };
    let test = in_test || has_cfg_test(m);
    let mut block = ctx.make(
        m.syntax(),
        format!("{}{}", parent.prefix, name.text()),
        name.syntax().text_range().start().into(),
        if test { TEST_MODULE } else { MODULE },
        !test && is_pub(m.syntax()),
        parent.decl,
    );
    let mut inner = Vec::new();
    let p = Parent { prefix: format!("{}::", block.symbol), decl: Some(&block) };
    items(ctx, list.items(), &p, test, &mut inner);
    block.members = inner
        .iter()
        .filter(|d| d.parent_key.as_ref() == Some(&block.key))
        .map(|d| LineRange::new(d.start, d.end))
        .collect();
    out.push(block);
    out.extend(inner);
}

/// Whether a visibility is `pub` exactly. `pub(crate)` and `pub(super)` are not
/// exported: nothing outside the crate can reach them.
fn is_pub(node: &SyntaxNode) -> bool {
    let vis = ast::Fn::cast(node.clone())
        .and_then(|x| x.visibility())
        .or_else(|| ast::Item::cast(node.clone()).and_then(|i| visibility_of(&i)))
        .or_else(|| ast::AssocItem::cast(node.clone()).and_then(|i| assoc_visibility(&i)));
    vis.is_some_and(|v| v.visibility_inner().is_none())
}

fn visibility_of(item: &ast::Item) -> Option<ast::Visibility> {
    match item {
        ast::Item::Const(x) => x.visibility(),
        ast::Item::Enum(x) => x.visibility(),
        ast::Item::Fn(x) => x.visibility(),
        ast::Item::Impl(x) => x.visibility(),
        ast::Item::MacroDef(x) => x.visibility(),
        ast::Item::MacroRules(x) => x.visibility(),
        ast::Item::Module(x) => x.visibility(),
        ast::Item::Static(x) => x.visibility(),
        ast::Item::Struct(x) => x.visibility(),
        ast::Item::Trait(x) => x.visibility(),
        ast::Item::TypeAlias(x) => x.visibility(),
        ast::Item::Union(x) => x.visibility(),
        _ => None,
    }
}

fn assoc_visibility(item: &ast::AssocItem) -> Option<ast::Visibility> {
    match item {
        ast::AssocItem::Const(x) => x.visibility(),
        ast::AssocItem::Fn(x) => x.visibility(),
        ast::AssocItem::TypeAlias(x) => x.visibility(),
        ast::AssocItem::MacroCall(_) => None,
    }
}

/// The path an attribute names, without its arguments: `tokio::test` for
/// `#[tokio::test(flavor = "multi_thread")]`.
fn attr_path(attr: &ast::Attr) -> String {
    let text = squash(&attr.syntax().text().to_string());
    let inner = text.trim_start_matches("#!").trim_start_matches('#').trim_start_matches('[').trim_end_matches(']');
    inner.split(['(', '=', ' ']).next().unwrap_or("").to_string()
}

/// Whether a function is a test. Recognizing a test by its attribute is
/// classification, not identity: the test's identity is still its position.
fn is_test_fn(f: &ast::Fn) -> bool {
    f.attrs().any(|a| {
        let path = attr_path(&a);
        let last = path.rsplit("::").next().unwrap_or("");
        last == "test" || last == "rstest" || last == "test_case" || last == "bench"
    })
}

/// Whether an item is compiled only for tests: `#[cfg(test)]`, or a `cfg(all(test, …))`.
fn has_cfg_test(item: &impl HasAttrs) -> bool {
    item.attrs().any(|a| {
        let text: String = a.syntax().text().to_string().chars().filter(|c| !c.is_whitespace()).collect();
        text.starts_with("#[cfg(")
            && text["#[cfg(".len()..].split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "test")
            && !text.contains("not(test")
    })
}

/// The type an impl is for, without generic arguments, so `impl<T> Foo<T>`
/// names its members `Foo::member`.
fn base_type_name(ty: &str) -> &str {
    let t = ty.trim_start_matches('&').trim_start_matches("mut ");
    t.split('<').next().unwrap_or(t)
}

/// Collapses runs of whitespace, so a type written across lines names its impl
/// on one.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a declaration covers any part of a changed span.
const fn overlaps(d: &Decl, r: LineRange) -> bool {
    d.start <= r.end && r.start <= d.end
}

/// Whether the change touched a declaration. A container counts only for
/// changed lines outside all its members, so an edit inside one method names
/// the method, not the method and the whole impl around it.
pub fn selected_by(d: &Decl, ranges: &[LineRange]) -> bool {
    if !ranges.iter().any(|r| overlaps(d, *r)) {
        return false;
    }
    if d.members.is_empty() {
        return true;
    }
    ranges.iter().any(|r| {
        (r.start.max(d.start)..=r.end.min(d.end))
            .any(|line| !d.members.iter().any(|m| m.start <= line && line <= m.end))
    })
}

/// The number of a declaration's lines the diff touched.
pub fn count_changed(d: &Decl, ranges: &[LineRange]) -> u32 {
    ranges
        .iter()
        .map(|r| {
            let lo = r.start.max(d.start);
            let hi = r.end.min(d.end);
            if lo <= hi { hi - lo + 1 } else { 0 }
        })
        .sum()
}

/// Orders declarations by where they live, so every stage walking them emits in
/// the same order on every run.
pub fn decl_cmp(a: &Decl, c: &Decl) -> std::cmp::Ordering {
    a.rel.cmp(&c.rel).then(a.start.cmp(&c.start)).then_with(|| a.symbol.cmp(&c.symbol))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r"//! File header, not documentation of the first item.

/// A config.
#[derive(Debug)]
pub struct Config {
    pub limit: u32,
}

// Detached by the blank line below.

fn helper() -> u32 {
    fn inner() -> u32 { 1 }
    inner()
}

impl Config {
    pub fn new() -> Self { Self { limit: 0 } }
    fn private(&self) {}
}

impl std::fmt::Display for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) }
}

pub trait Store {
    fn get(&self) -> u32;
}

pub(crate) const MAX: u32 = 3;

mod inner {
    pub fn deep() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works() {
        assert_eq!(helper(), 1);
    }
}
";

    fn by_symbol<'a>(ds: &'a [Decl], s: &str) -> &'a Decl {
        ds.iter()
            .find(|d| d.symbol == s)
            .unwrap_or_else(|| panic!("no decl {s}: {:?}", ds.iter().map(|d| &d.symbol).collect::<Vec<_>>()))
    }

    #[test]
    fn shapes() {
        let ds = decls_in(SRC, "src/lib.rs");
        let syms: Vec<(&str, &str, bool)> = ds.iter().map(|d| (d.symbol.as_str(), d.kind, d.exported)).collect();
        assert_eq!(
            syms,
            vec![
                ("Config", "struct", true),
                ("helper", "function", false),
                ("helper::inner", "function", false),
                ("impl Config", "impl", false),
                ("Config::new", "method", true),
                ("Config::private", "method", false),
                ("impl std::fmt::Display for Config", "impl", true),
                ("Config::fmt", "method", true),
                ("Store", "trait", true),
                ("Store::get", "method", true),
                ("MAX", "const", false),
                ("inner", "module", false),
                ("inner::deep", "function", true),
                ("tests", "test module", false),
                ("tests::works", "test", false),
            ]
        );
    }

    #[test]
    fn attached_comments_and_attributes_start_the_decl() {
        let ds = decls_in(SRC, "src/lib.rs");
        let config = by_symbol(&ds, "Config");
        assert_eq!((config.start, config.end), (3, 7), "doc comment and derive attach; file header does not");
        let helper = by_symbol(&ds, "helper");
        assert_eq!(helper.start, 11, "a comment separated by a blank line is not attached");
    }

    #[test]
    fn identity_and_members() {
        let ds = decls_in(SRC, "src/lib.rs");
        let imp = by_symbol(&ds, "impl Config");
        let new = by_symbol(&ds, "Config::new");
        assert_eq!(new.parent_key.as_deref(), Some(imp.key.as_str()));
        assert_eq!(new.ancestors, vec![imp.key.clone()]);
        assert_eq!(imp.members.len(), 2);
        assert_eq!(&SRC[new.name_offset as usize..new.name_offset as usize + 3], "new");
        let works = by_symbol(&ds, "tests::works");
        assert_eq!(works.ancestors.len(), 1);
    }

    #[test]
    fn selection_prefers_members() {
        let ds = decls_in(SRC, "src/lib.rs");
        let imp = by_symbol(&ds, "impl Config");
        let new = by_symbol(&ds, "Config::new");
        let inside = [LineRange::new(new.start, new.start)];
        assert!(selected_by(new, &inside));
        assert!(!selected_by(imp, &inside));
        assert!(selected_by(imp, &[LineRange::new(imp.start, imp.start)]));
        assert_eq!(count_changed(new, &[LineRange::new(1, 100)]), 1);
    }
}
