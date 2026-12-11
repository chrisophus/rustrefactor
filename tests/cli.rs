//! The command line: the usage errors redline shows verbatim, and the JSON it
//! reads.

mod common;

use std::process::{Command, Output};

use common::{Fixture, LIB_CRATE};

fn run(args: &[&str], cwd: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustrefactor")).args(args).current_dir(cwd).output().expect("run rustrefactor")
}

fn stderr_first_line(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("").to_string()
}

#[test]
fn usage_errors() {
    let dir = std::env::temp_dir();
    let cases: &[(&[&str], &str)] = &[
        (&[], "usage: rustrefactor context --changed <ref>"),
        (&["frobnicate"], "unknown command: frobnicate"),
        (&["context"], "context needs --changed <ref>"),
        (
            &["context", "--changed", "main", "--budget", "100"],
            "--budget does not apply to --changed; expansions are emitted whole for the consumer to rank",
        ),
        (&["context", "--changed", "main", "Foo"], "context --changed takes no symbol argument (got \"Foo\")"),
        (&["context", "--changed", "main", "--bogus"], "unknown flag --bogus"),
        (&["context", "--changed"], "--changed needs a value"),
        (&["context", "--changed", "main", "--json=1"], "--json takes no value"),
        (
            &["context", "--changed", "main", "--history-revisions", "0"],
            "--history-revisions must be at least 1 (got 0); omit it for the default",
        ),
        (&["context", "--changed", "main", "--history-spans", "x"], "--history-spans takes a whole number (got \"x\")"),
    ];
    for (args, want) in cases {
        let o = run(args, &dir);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(stderr_first_line(&o).starts_with(want), "{args:?}: {}", stderr_first_line(&o));
        assert!(o.stdout.is_empty(), "{args:?} wrote stdout");
    }
}

#[test]
fn a_failed_abort_point_names_itself_on_the_first_line() {
    let f = Fixture::new(LIB_CRATE);
    let o = run(&["context", "--changed", "no-such-ref", "--json"], f.path());
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr_first_line(&o).starts_with("resolve the merge base with no-such-ref:"), "{}", stderr_first_line(&o));
}

#[test]
fn json_is_the_envelope_and_version_prints() {
    let f = Fixture::new(LIB_CRATE);
    f.edit("src/reexp.rs", "    c.limit\n", "    c.limit * 2\n");
    let o = run(&["context", "--changed", "HEAD", "--json", "--history-revisions=1"], f.path());
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = String::from_utf8(o.stdout).expect("utf8");
    assert!(text.ends_with("}\n"));
    let env: rustrefactor::envelope::Envelope = serde_json::from_str(&text).expect("parse envelope");
    assert_eq!(env.provider.name, "rustrefactor");
    assert_eq!(env.provider.language, "rust");
    assert!(env.prompt_fragment.starts_with("Reviewing Rust."));
    let history = env.expansions.iter().find(|e| e.role == "history").expect("history");
    assert_eq!(history.details.get("revisions").map(String::as_str), Some("1"));

    let summary = run(&["context", "--changed", "HEAD"], f.path());
    let text = String::from_utf8(summary.stdout).expect("utf8");
    assert!(text.starts_with("context envelope v1  base "), "{text}");
    assert!(text.contains("\nsymbols: 1\n"), "{text}");

    let v = run(&["--version"], f.path());
    assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), env!("CARGO_PKG_VERSION"));
}
