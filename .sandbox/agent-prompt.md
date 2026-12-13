This project is rustrefactor, a Rust refactoring tool for agents. The code is in `src/`, tests in `tests/`.

- When a ticket leaves product or design choices open, even ones it says are for a person, pick the
  simplest reasonable option, build it, and list the choices you made at the top of the pull request
  so they can be changed in review. Start permissive and leave tightening for later. Stop and ask only
  when the change would delete data, cannot be undone, or would expose a secret. The other rules here
  still apply.
- Read `README.md` and `rustrefactor.md` before changing behaviour; keep them true when the code changes.
- Every change needs a test in `tests/` next to the ones already there.
- The crates are fetched and there is no network: build with `CARGO_HOME="$SANDBOX_SLOT_DIR/cargo-home" cargo ... --offline`.
  Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` for what you changed, and say in
  your reply what you ran and what it said. The first build in a slot takes a few minutes. Do not add
  dependencies unless the issue asks for one.
- Add a line to `CHANGELOG.md` for a change a user would notice.
