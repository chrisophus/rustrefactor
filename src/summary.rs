//! Renders an envelope as a few lines for a person at a terminal. The JSON is
//! what the consumer reads; this exists so a human can see whether the provider
//! found what they expected. Ports tsrefactor's `summary.ts`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::envelope::Envelope;

pub fn summary(env: &Envelope) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "context envelope v{}  base {}  provider {} {}",
        env.schema_version,
        short_sha(&env.base_sha),
        env.provider.name,
        env.provider.version
    );
    let mut classes = BTreeMap::new();
    let mut symbols = 0;
    let mut generated = 0;
    for f in &env.files {
        *classes.entry(f.class.as_str()).or_insert(0) += 1;
        symbols += f.symbols.len();
        if f.generated {
            generated += 1;
        }
    }
    let _ = writeln!(out, "files: {} ({})", env.files.len(), counts(&classes));
    if generated > 0 {
        let _ = writeln!(out, "generated: {generated} file(s) flagged for summary rather than reading");
    }
    let _ = writeln!(out, "symbols: {symbols}");
    let mut roles = BTreeMap::new();
    for e in &env.expansions {
        *roles.entry(e.role.as_str()).or_insert(0) += 1;
    }
    let _ = writeln!(out, "expansions: {} ({})", env.expansions.len(), counts(&roles));
    for n in &env.notes {
        let _ = writeln!(out, "note: {n}");
    }
    out
}

/// A count map with its keys sorted, so the same envelope prints the same line.
fn counts(m: &BTreeMap<&str, usize>) -> String {
    if m.is_empty() {
        return "none".into();
    }
    m.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
}

fn short_sha(sha: &str) -> &str {
    if sha.is_empty() {
        return "(none)";
    }
    &sha[..sha.len().min(12)]
}
