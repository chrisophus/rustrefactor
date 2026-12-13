//! End-to-end: a real git repository, a real change, the envelope for it.

mod common;

use common::{Fixture, LIB_CRATE, detail, one, role, scopes};
use rustrefactor::envelope::{ROLES, encode, validate};

#[test]
fn a_caller_reached_only_through_a_renamed_reexport_is_found() {
    // The edge name matching cannot bind: `run` never writes `compute`; it
    // calls `calc`, which `pub use reexp::compute as calc` makes the same item.
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/reexp.rs", "    c.limit\n", "    c.limit * 2\n");
    let env = f.envelope();
    validate(&env).expect("valid envelope");

    let enclosing = one(&env, "enclosing", "src/reexp.rs:compute");
    assert_eq!((enclosing.start_line, enclosing.end_line), (3, 5));
    assert_eq!(enclosing.priority, 81, "exported, one changed line");

    let caller = one(&env, "caller", "src/lib.rs:run");
    assert_eq!(detail(caller, "kind"), "call-site");
    assert_eq!(detail(caller, "line"), "10");
    assert_eq!(detail(caller, "calls"), "src/reexp.rs:compute");
    assert!(caller.content.contains("calc(c) + store::total(&s)"), "the whole calling function ships");

    let ty = one(&env, "type", "src/config.rs:Config");
    assert_eq!(detail(ty, "via"), "signature");

    // run_works never names compute; it reaches it through run.
    let test = one(&env, "test", "src/lib.rs:tests::run_works");
    assert_eq!(detail(test, "hop"), "2");
    assert_eq!(detail(test, "reaches"), "src/lib.rs:run");

    let files: Vec<(&str, &str, Vec<String>)> =
        env.files.iter().map(|f| (f.path.as_str(), f.class.as_str(), f.symbols.clone())).collect();
    assert_eq!(files, vec![("src/reexp.rs", "source", vec!["compute".to_string()])]);
}

#[test]
fn a_changed_impl_method_brings_the_other_impls_of_its_trait() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/store.rs", "{ Some(0) }", "{ Some(1) }");
    let env = f.envelope();

    let enclosing = one(&env, "enclosing", "src/store.rs:MemStore::get");
    assert_eq!(detail(enclosing, "container"), "impl Store for MemStore");
    assert_eq!(enclosing.content, "    fn get(&self, _k: &str) -> Option<u32> { Some(1) }\n");

    let sibling = one(&env, "sibling", "src/store.rs:impl Store for DiskStore");
    assert_eq!(detail(sibling, "interface"), "src/store.rs:Store");
    assert_eq!(detail(sibling, "peerOf"), "src/store.rs:MemStore");
    assert!(sibling.content.starts_with("impl Store for DiskStore {"));

    let tr = one(&env, "type", "src/store.rs:Store");
    assert_eq!(detail(tr, "kind"), "trait");
}

#[test]
fn a_changed_trait_method_brings_implementations_and_dyn_callers() {
    let f = Fixture::new(LIB_CRATE);
    f.edit(
        "src/store.rs",
        "    fn get(&self, k: &str) -> Option<u32>;\n",
        "    fn get(&self, k: &str) -> Option<u64>;\n",
    );
    let env = f.envelope();

    one(&env, "enclosing", "src/store.rs:Store::get");
    let impls = scopes(&env, "sibling");
    assert_eq!(
        impls,
        vec!["src/store.rs:impl Store for MemStore", "src/store.rs:impl Store for DiskStore"],
        "same priority, so position order"
    );
    for e in role(&env, "sibling") {
        assert_eq!(detail(e, "implementsChanged"), "true");
    }
    // `s.get(...)` through `&dyn Store` resolves to the trait method.
    let caller = one(&env, "caller", "src/store.rs:total");
    assert_eq!(detail(caller, "kind"), "call-site");
    // The impls' own `fn get` lines answer the trait; they are definitions,
    // not callers.
    assert!(!scopes(&env, "caller").iter().any(|s| s.contains("::get")));
}

#[test]
fn a_struct_header_change_keeps_every_use_of_the_type() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/config.rs", "pub struct Config {\n", "#[derive(Clone)]\npub struct Config {\n");
    let env = f.envelope();

    one(&env, "enclosing", "src/config.rs:Config");
    let test = one(&env, "test", "src/lib.rs:tests::run_works");
    assert_eq!(detail(test, "covers"), "src/config.rs:Config");
    assert_eq!(detail(test, "hop"), "");
    // The test module's use is a test, not a caller.
    assert!(!scopes(&env, "caller").iter().any(|s| s.contains("tests")));
    let callers = scopes(&env, "caller");
    assert!(callers.contains(&"src/reexp.rs:compute".to_string()), "callers: {callers:?}");
    assert!(callers.contains(&"src/lib.rs:run".to_string()), "callers: {callers:?}");
}

#[test]
fn a_field_added_to_a_widely_used_struct_expands_no_mention_of_the_type() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/config.rs", "    pub limit: Limit,\n", "    pub limit: Limit,\n    pub name: String,\n");
    let env = f.envelope();

    one(&env, "enclosing", "src/config.rs:Config");
    assert!(role(&env, "caller").is_empty(), "callers: {:?}", scopes(&env, "caller"));
    assert!(role(&env, "test").is_empty(), "tests: {:?}", scopes(&env, "test"));
    // The field's type alias is still the struct's shape.
    let limit = one(&env, "type", "src/config.rs:Limit");
    assert_eq!(detail(limit, "via"), "declared");
}

#[test]
fn an_edited_field_follows_the_code_that_uses_that_field_only() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/config.rs", "    pub limit: Limit,\n", "    pub limit: u64,\n");
    let env = f.envelope();

    // `compute` reads `c.limit`; `run` only passes the config along.
    let caller = one(&env, "caller", "src/reexp.rs:compute");
    assert_eq!(detail(caller, "calls"), "src/config.rs:Config.limit");
    assert_eq!(scopes(&env, "caller"), vec!["src/reexp.rs:compute"]);
    // The test names the field in a struct literal.
    let test = one(&env, "test", "src/lib.rs:tests::run_works");
    assert_eq!(detail(test, "covers"), "src/config.rs:Config.limit");
    assert_eq!(scopes(&env, "test"), vec!["src/lib.rs:tests::run_works"]);
}

#[test]
fn a_field_line_changed_only_in_white_space_is_not_a_changed_field() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/config.rs", "    pub limit: Limit,\n", "    pub limit:  Limit,\n");
    let env = f.envelope();

    one(&env, "enclosing", "src/config.rs:Config");
    assert!(role(&env, "caller").is_empty(), "callers: {:?}", scopes(&env, "caller"));
    assert!(role(&env, "test").is_empty(), "tests: {:?}", scopes(&env, "test"));
}

#[test]
fn a_changed_function_brings_what_it_calls() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/lib.rs", "    calc(c) + store::total(&s)\n", "    calc(c) + store::total(&s) + 1\n");
    let env = f.envelope();

    one(&env, "enclosing", "src/lib.rs:run");
    // The callee through the alias resolves to where it is written.
    let callee = one(&env, "callee", "src/reexp.rs:compute");
    assert_eq!(detail(callee, "calledBy"), "src/lib.rs:run");
    one(&env, "callee", "src/store.rs:total");
    let test = one(&env, "test", "src/lib.rs:tests::run_works");
    assert_eq!(detail(test, "testFor"), "run");
}

#[test]
fn every_empty_role_is_explained_and_output_is_deterministic() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/reexp.rs", "    c.limit\n", "    c.limit * 2\n");
    let a = encode(&f.envelope());
    let b = encode(&f.envelope());
    assert_eq!(a, b, "the same revision must produce the same bytes");
    let env = f.envelope();
    for r in ROLES {
        let present = !role(&env, r).is_empty();
        let noted = env.notes.iter().any(|n| n.starts_with(&format!("no {r} expansions:")));
        assert!(present ^ noted, "role {r}: present={present} noted={noted}");
    }
    assert!(!f.path().join("Cargo.lock").exists(), "the load must not leave a lockfile in the reviewed tree");
}

#[test]
fn a_rust_file_outside_any_workspace_degrades_to_syntax() {
    let f = Fixture::new(&[("scripts/tool.rs", "fn main() {\n    println!(\"a\");\n}\n")]);
    f.edit("scripts/tool.rs", "\"a\"", "\"b\"");
    let env = f.envelope();
    one(&env, "enclosing", "scripts/tool.rs:main");
    assert!(env.notes.iter().any(|n| n.contains("no Cargo.toml owns the changed Rust files")), "{:#?}", env.notes);
    assert!(env.notes.iter().any(|n| n == "no caller expansions: no workspace was loaded, so no symbol was resolved"));
    assert_eq!(role(&env, "history").len(), 1);
}

#[test]
fn a_deleted_function_carries_its_history_under_removal() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/store.rs", "pub struct DiskStore;\n\nimpl Store for DiskStore {\n    fn get(&self, _k: &str) -> Option<u32> { None }\n}\n\n", "");
    let env = f.envelope();
    let removal = role(&env, "removal");
    assert_eq!(removal.len(), 1);
    assert_eq!((removal[0].start_line, removal[0].end_line), (13, 18));
    assert_eq!(removal[0].priority, 120);
    assert!(removal[0].content.contains("base"), "git log -L output names the commit");
}

#[test]
fn a_deleted_file_is_in_the_manifest_with_no_declarations() {
    let f = Fixture::new(LIB_CRATE);
    f.remove("src/config.rs");
    let env = f.envelope();
    assert_eq!(env.files.len(), 1);
    assert_eq!(env.files[0].path, "src/config.rs");
    assert_eq!(env.files[0].symbols, [] as [std::string::String; 0]);
    assert_eq!(role(&env, "enclosing"), [] as [&rustrefactor::envelope::Expansion; 0]);
    assert!(env.notes.iter().any(|n| n == "no enclosing expansions: the change resolved to no Rust declaration"));
}
