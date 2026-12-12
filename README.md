# rustrefactor

A Rust context provider for redline, the Rust sibling of gorefactor's and tsrefactor's
`context --changed`. For a change, it emits redline's context envelope: every changed file
classified, and the code a reviewer needs that the diff does not carry. That means the enclosing
items, their callers and callees, the history of changed and deleted lines, the types a changed
signature names, the other implementations of a trait a changed type implements, and the tests that
reach a changed item.

Symbols are resolved by rust-analyzer, linked in as a library through its `ra_ap_*` crates, never
by matching text. Callers are found through `use` paths, `pub use` re-exports, method calls through
`dyn Trait`, and `#[cfg(test)]` modules. Callers reached through a renamed import
(`use crate::store::compute as calc;`) are found too, which rust-analyzer's own reference search
misses: the alias name finds the candidates, and a candidate counts only when rust-analyzer resolves
it to the changed item.

## Install

A release has a binary for macOS (arm64, x86_64) and Linux (x86_64, arm64). Download the tarball
for your platform from https://github.com/chrisophus/rustrefactor/releases, check it against
`checksums.txt`, and put `rustrefactor` on your PATH. The Linux binaries are built on Ubuntu 24.04
and need glibc 2.39 or newer.

To build from source instead:

```sh
make install   # cargo install --path . --locked: puts `rustrefactor` in ~/.cargo/bin
```

It needs a Rust toolchain with the `rust-src` component (`rustup component add rust-src`), which is
where rust-analyzer reads the standard library from. Without it the envelope still ships, with a
note, and resolution through std traits is incomplete. The first build compiles rust-analyzer and
takes a few minutes.

`make help` lists the other targets (`build`, `check`, `test`, `lint`, `fmt`).

## Use

```sh
rustrefactor context --changed <ref> [--in <path>] [--json]
                     [--history-revisions <n>] [--history-spans <n>]
```

- `--changed <ref>`: measure the change from the merge base of `<ref>` and `HEAD` to the working
  tree, untracked files included.
- `--in <path>`: any directory inside the work tree (default: the current directory). The
  `Cargo.toml` is found by walking up from each changed file, so a crate kept in a subdirectory
  needs no flag. When the change spans several workspaces, the one owning the most changed files is
  loaded, and a note names it.
- `--json`: the envelope redline reads. Without it, a short summary for a person.
- `--history-revisions <n>`: how far back the history and removal roles read per span (default 3).
- `--history-spans <n>`: how many spans of one file get their own history (default 3).

Output is byte-identical for the same revision. `--budget` is refused: expansions are emitted whole
for redline to rank and cut.

### What it does not do

Nothing in the reviewed tree is executed. Build scripts are not run and no proc-macro server is
started, so code that `build.rs` or a proc macro generates is not seen. Derives still resolve as
names. Nothing is fetched either: cargo runs offline, and a workspace whose dependencies are not on
disk is loaded without them, with a note saying types from dependencies were not resolved. If
`cargo metadata` creates a `Cargo.lock` in a crate that has none, it is removed after the load.

A local whose type is only inferred (`let s = make();`) does not bring that type into the type
role. Signatures are always written out in Rust, so this only affects function bodies.

Loading a workspace takes rust-analyzer's memory: about 1.5 GB and five seconds for a workspace
with two hundred dependencies.

## With redline

Add to the reviewed repository's `.redline.yml`:

```yaml
context:
  - name: rustrefactor
    command: rustrefactor
    args: ["context", "--changed", "{{base}}", "--json"]
    scope: ["**/*.rs"]
```

redline ships no analysis pane that reads Rust, so its report still lists changed `.rs` files under
pane coverage as unexamined. The context layer is what this provider covers, and it reports each
empty role with the reason it is empty.

## Develop

```sh
make check   # cargo fmt --check, clippy with warnings as errors, cargo test: what CI runs
cargo test   # unit tests, end-to-end tests on throwaway git repositories, and a redline
             # end-to-end test that skips when redline is not on PATH
```

Dependencies are compiled optimized even in dev and test builds, because rust-analyzer unoptimized
is about ten times slower and the end-to-end tests load real workspaces.

Linting follows gorefactor and tsrefactor: nothing here re-implements a check an off-the-shelf
linter already does. Clippy's pedantic and nursery sets are on, with the size and shape thresholds
the other two providers use in `clippy.toml` (75-line functions, cognitive complexity 15, nesting
5).

The `ra_ap_*` crates are pinned to one exact version. Their API changes between releases, so
upgrading is a deliberate change, made together with whatever the new API needs.

`rustrefactor.md` is the design: what each module ports from tsrefactor, and the decisions made
where Rust differs from TypeScript and Go.
