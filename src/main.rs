//! The rustrefactor command. Ports tsrefactor's `cli.ts` (gorefactor's
//! `cmd_context_changed.go`): `context --changed <ref>` writes the context
//! envelope for a whole change.
//!
//! Redline runs this with cwd set to the tree under review and shows stderr
//! verbatim on failure, so the first line of stderr is always the diagnosis.

use std::io::Write as _;
use std::process::ExitCode;

use rustrefactor::changectx::{Options, build};
use rustrefactor::envelope::encode;
use rustrefactor::summary::summary;

const USAGE: &str = "usage: rustrefactor context --changed <ref> [--in <path>] [--json] [--history-revisions <n>] [--history-spans <n>]";

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum Failure {
    Usage(String),
    Run(String),
}

#[derive(Default)]
struct ContextArgs {
    changed: Option<String>,
    root: Option<String>,
    budget: Option<String>,
    history_revisions: Option<String>,
    history_spans: Option<String>,
    json: bool,
    positional: Vec<String>,
}

fn parse_context_args(args: &[String]) -> Result<ContextArgs, Failure> {
    let mut out = ContextArgs::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if !arg.starts_with("--") {
            out.positional.push(arg.clone());
            continue;
        }
        let (name, inline) = arg.split_once('=').map_or((arg.as_str(), None), |(n, v)| (n, Some(v.to_string())));
        if name == "--json" {
            if inline.is_some() {
                return Err(Failure::Usage(format!("{name} takes no value")));
            }
            out.json = true;
            continue;
        }
        if !matches!(name, "--changed" | "--in" | "--budget" | "--history-revisions" | "--history-spans") {
            return Err(Failure::Usage(format!("unknown flag {name}")));
        }
        let value = match inline {
            Some(v) => v,
            None if i < args.len() => {
                i += 1;
                args[i - 1].clone()
            }
            None => return Err(Failure::Usage(format!("{name} needs a value"))),
        };
        match name {
            "--changed" => out.changed = Some(value),
            "--in" => out.root = Some(value),
            "--history-revisions" => out.history_revisions = Some(value),
            "--history-spans" => out.history_spans = Some(value),
            _ => out.budget = Some(value),
        }
    }
    Ok(out)
}

/// Reads a count flag. Unset stays `None`, which build reads as its default;
/// zero or less is refused rather than silently emptying a role.
fn positive_flag(name: &str, raw: Option<&str>) -> Result<Option<u32>, Failure> {
    let Some(raw) = raw else { return Ok(None) };
    let n: i64 = raw.parse().map_err(|_| Failure::Usage(format!("{name} takes a whole number (got \"{raw}\")")))?;
    if n < 1 {
        return Err(Failure::Usage(format!("{name} must be at least 1 (got {n}); omit it for the default")));
    }
    u32::try_from(n).map(Some).map_err(|_| Failure::Usage(format!("{name} is too large (got {n})")))
}

/// Serves `context --changed <ref>`. There is no per-symbol mode: this provider
/// only describes whole changes.
fn context_command(args: &[String]) -> Result<String, Failure> {
    let a = parse_context_args(args)?;
    let changed =
        a.changed.filter(|c| !c.is_empty()).ok_or_else(|| Failure::Usage("context needs --changed <ref>".into()))?;
    if let Some(p) = a.positional.first() {
        return Err(Failure::Usage(format!("context --changed takes no symbol argument (got \"{p}\")")));
    }
    if a.budget.is_some() {
        return Err(Failure::Usage(
            "--budget does not apply to --changed; expansions are emitted whole for the consumer to rank".into(),
        ));
    }
    let opts = Options {
        root: a.root,
        base_ref: changed,
        version: VERSION.into(),
        history_revisions: positive_flag("--history-revisions", a.history_revisions.as_deref())?,
        history_ranges_per_file: positive_flag("--history-spans", a.history_spans.as_deref())?,
    };
    let env = build(&opts).map_err(Failure::Run)?;
    Ok(if a.json { encode(&env) } else { summary(&env) })
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = argv.first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    };
    match cmd.as_str() {
        "version" | "--version" | "-version" => {
            println!("{VERSION}");
            return ExitCode::SUCCESS;
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        "context" => {}
        other => {
            eprintln!("unknown command: {other}\n{USAGE}");
            return ExitCode::from(1);
        }
    }
    match context_command(&argv[1..]) {
        Ok(out) => {
            let mut stdout = std::io::stdout().lock();
            if stdout.write_all(out.as_bytes()).and_then(|()| stdout.flush()).is_err() {
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        Err(Failure::Usage(msg)) => {
            eprintln!("{msg}\n{USAGE}");
            ExitCode::from(1)
        }
        Err(Failure::Run(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(1)
        }
    }
}
