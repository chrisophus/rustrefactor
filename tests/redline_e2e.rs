//! End to end with the consumer: redline discovers rustrefactor from
//! `.redline.yml`, runs it against the change, and keeps its envelope in the
//! session. Skipped when redline is not installed, since it is a separate
//! program this repository does not build.

mod common;

use std::path::Path;
use std::process::Command;

use common::{Fixture, LIB_CRATE};
use rustrefactor::envelope::Envelope;

const REDLINE_YML: &str = r#"context:
  - name: rustrefactor
    command: rustrefactor
    args: ["context", "--changed", "{{base}}", "--json"]
    scope: ["**/*.rs"]
"#;

fn redline_installed() -> bool {
    Command::new("sh").args(["-c", "command -v redline"]).output().is_ok_and(|o| o.status.success())
}

#[test]
fn redline_runs_rustrefactor_as_a_context_provider_and_keeps_its_envelope() {
    if !redline_installed() {
        eprintln!("skipped: redline is not on PATH");
        return;
    }
    let mut files = LIB_CRATE.to_vec();
    files.push((".redline.yml", REDLINE_YML));
    let f = Fixture::new(&files);
    f.edit("src/reexp.rs", "    c.limit\n", "    c.limit * 2\n");

    // redline finds the provider on PATH; put this build's binary first.
    let bin = Path::new(env!("CARGO_BIN_EXE_rustrefactor")).parent().expect("bin dir");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("redline")
        .args(["run", "--base", "HEAD", "--no-lint", "--file", "--session", "e2e"])
        .current_dir(f.path())
        .env("PATH", path)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("run redline");
    assert!(
        out.status.success(),
        "redline run failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let session_path = f.path().join(".redline/sessions/e2e/session.json");
    let text = std::fs::read_to_string(&session_path).expect("session.json");
    let session: serde_json::Value = serde_json::from_str(&text).expect("parse session");
    let envelopes: Vec<Envelope> =
        serde_json::from_value(session.get("envelopes").cloned().unwrap_or_default()).expect("envelopes");
    let ours = envelopes.iter().find(|e| e.provider.name == "rustrefactor").unwrap_or_else(|| {
        panic!("no rustrefactor envelope: {:?}", envelopes.iter().map(|e| &e.provider.name).collect::<Vec<_>>())
    });
    assert!(ours.prompt_fragment.starts_with("Reviewing Rust."));
    assert!(
        ours.expansions.iter().any(|x| x.role == "caller"
            && x.file == "src/lib.rs"
            && x.details.get("line").map(String::as_str) == Some("10")),
        "the call through the renamed re-export did not reach the session"
    );
    // redline ships no analysis pane that reads Rust, so its pane coverage
    // lists the file as unexamined whatever this provider does. What this
    // provider owns is the context layer: the file is inside its scope, and
    // its gaps are reported by role rather than as a provider that said nothing.
    let unknowns = session.pointer("/report/unknowns").and_then(|u| u.as_array()).cloned().unwrap_or_default();
    let messages: Vec<&str> = unknowns.iter().filter_map(|u| u.get("message")?.as_str()).collect();
    assert!(
        !messages.iter().any(|m| m.contains("outside every configured context provider's scope")),
        "a Rust file was left without a context provider: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.starts_with("rustrefactor resolved ") && m.contains("1 caller")),
        "redline did not credit rustrefactor's context: {messages:?}"
    );
}
