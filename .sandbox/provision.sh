#!/usr/bin/env bash
# Once per slot, in its fresh worktree, before the agent has run there: the crates CI builds with,
# fetched into the slot. The agent and the checks then build with no network.
set -euo pipefail
export CARGO_HOME="${SANDBOX_SLOT_DIR:?}/cargo-home"
cargo fetch --locked
