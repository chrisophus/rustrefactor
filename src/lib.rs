//! rustrefactor: a Rust context provider for redline, the sibling of
//! gorefactor's and tsrefactor's `context --changed`. See `rustrefactor.md`.

pub mod builder;
pub mod changectx;
pub mod classify;
pub mod decls;
pub mod envelope;
pub mod expand;
pub mod expand_callees;
pub mod expand_indirect;
pub mod expand_types;
pub mod expand_uses;
pub mod git;
pub mod project;
pub mod prompt;
pub mod resolve;
pub mod summary;
