# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- A struct or union that only gains or edits named fields now brings the callers and tests that
  use those fields, not every function that mentions the type. They are named `Type.member` in
  `details.calls` and `details.covers`.

## [0.1.0] - 2026-12-11

First release. A Rust context provider for redline, mirroring gorefactor's and
tsrefactor's `context --changed` for a workspace resolved through rust-analyzer.

### Added
- `rustrefactor context --changed <ref> [--in <path>] [--json]`: the Rust
  sibling of gorefactor's and tsrefactor's context provider for redline. One
  rust-analyzer load, one pass resolving every changed span to its
  declaration, then the `enclosing`, `caller`, `callee`, `removal`, `type`,
  `sibling`, `test`, `history` and `indirect-caller` roles.
- Callers reached through `use ... as ...` renames, which rust-analyzer's own
  reference search does not find. Candidates come from the alias names, and a
  candidate counts only when rust-analyzer resolves it to the changed item.
- Unit tests inside `#[cfg(test)]` modules count as tests, not callers.
- `--history-revisions` and `--history-spans`, as in tsrefactor.
- Release binaries for macOS (arm64, x86_64) and Linux (x86_64, arm64).

[Unreleased]: https://github.com/chrisophus/rustrefactor/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/chrisophus/rustrefactor/releases/tag/v0.1.0
