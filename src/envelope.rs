//! The context envelope: the wire contract between redline and a language
//! provider. Redline owns the schema and the role vocabulary; this is the Rust
//! port of tsrefactor's `envelope.ts`, itself checked against redline's
//! `internal/envelope/envelope.go`.
//!
//! Symbol and scope are opaque strings on the far side. Anything that only
//! makes sense for Rust goes in `details`, which redline renders generically.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The version of the wire format this crate writes. The consumer refuses a
/// version it does not know rather than reading fields that may have moved.
pub const SCHEMA_VERSION: u32 = 1;

pub const PROVIDER_NAME: &str = "rustrefactor";
pub const PROVIDER_LANGUAGE: &str = "rust";

/// The closed role vocabulary, in the order the consumer ranks it. Inventing a
/// role here would rank it last on the far side.
pub const ROLES: [&str; 9] =
    ["enclosing", "caller", "callee", "removal", "type", "sibling", "test", "history", "indirect-caller"];

/// Sorts a role redline does not know after every role it does.
const UNKNOWN_ROLE_RANK: usize = 99;

/// The role's ordering position and whether it is known.
pub fn role_rank(role: &str) -> (usize, bool) {
    ROLES.iter().position(|r| *r == role).map_or((UNKNOWN_ROLE_RANK, false), |i| (i, true))
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
const fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
}

/// One changed file in the manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub path: String,
    pub class: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub generated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<String>,
}

/// One piece of context beyond the diff. Priority orders expansions within a
/// role and nothing else. Lines are 1-based and inclusive; zero means the
/// expansion has no line span.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Expansion {
    pub role: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub priority: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start_line: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub end_line: u32,
    pub content: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub details: BTreeMap<String, String>,
}

/// This provider's answer for one change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub schema_version: u32,
    pub provider: Provider,
    #[serde(default, rename = "baseSHA", skip_serializing_if = "String::is_empty")]
    pub base_sha: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expansions: Vec<Expansion>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_fragment: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Reports whether an envelope is one redline can spend. It checks the frame,
/// never the contents: a provider that found nothing is a legitimate answer.
///
/// # Errors
/// A wrong schema version, a missing provider name, or an expansion with no role.
pub fn validate(env: &Envelope) -> Result<(), String> {
    if env.schema_version != SCHEMA_VERSION {
        return Err(format!("envelope schema version {}, want {SCHEMA_VERSION}", env.schema_version));
    }
    if env.provider.name.trim().is_empty() {
        return Err("envelope names no provider".into());
    }
    if let Some(i) = env.expansions.iter().position(|x| x.role.is_empty()) {
        return Err(format!("expansion {i} has no role"));
    }
    Ok(())
}

/// The roles the envelope uses that redline does not rank, sorted. Reported
/// rather than rejected, so a provider one version ahead degrades rather than
/// fails.
pub fn unknown_roles(env: &Envelope) -> Vec<String> {
    let mut out: Vec<String> =
        env.expansions.iter().filter(|x| !role_rank(&x.role).1).map(|x| x.role.clone()).collect();
    out.sort();
    out.dedup();
    out
}

/// Renders the envelope as the JSON the consumer reads: two-space indent, one
/// trailing newline, fields in struct order and `details` keys sorted, because
/// the same revision must produce the same bytes.
pub fn encode(env: &Envelope) -> String {
    let mut s = serde_json::to_string_pretty(env).unwrap_or_else(|e| {
        // Serializing plain strings and numbers cannot fail; if it ever does,
        // say so in a shape the consumer can still read.
        format!("{{\"schemaVersion\": {SCHEMA_VERSION}, \"error\": \"{e}\"}}")
    });
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> Envelope {
        Envelope {
            schema_version: SCHEMA_VERSION,
            provider: Provider {
                name: PROVIDER_NAME.into(),
                version: String::new(),
                language: PROVIDER_LANGUAGE.into(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn encode_omits_empty_fields_but_keeps_content_and_version() {
        let mut env = minimal();
        env.expansions.push(Expansion { role: "enclosing".into(), content: String::new(), ..Default::default() });
        let s = encode(&env);
        assert_eq!(
            s,
            "{\n  \"schemaVersion\": 1,\n  \"provider\": {\n    \"name\": \"rustrefactor\",\n    \"version\": \"\",\n    \"language\": \"rust\"\n  },\n  \"expansions\": [\n    {\n      \"role\": \"enclosing\",\n      \"content\": \"\"\n    }\n  ]\n}\n"
        );
    }

    #[test]
    fn encode_sorts_details_and_writes_camel_case() {
        let mut env = minimal();
        env.base_sha = "abc".into();
        let mut details = BTreeMap::new();
        details.insert("z".into(), "1".into());
        details.insert("a".into(), "2".into());
        env.expansions.push(Expansion {
            role: "caller".into(),
            priority: 80,
            start_line: 3,
            end_line: 4,
            content: "x\n".into(),
            details,
            ..Default::default()
        });
        let s = encode(&env);
        assert!(s.contains("\"baseSHA\": \"abc\""));
        assert!(s.contains("\"startLine\": 3"));
        assert!(s.find("\"a\"").unwrap() < s.find("\"z\"").unwrap());
    }

    #[test]
    fn role_rank_orders_known_roles_and_sinks_unknown() {
        assert_eq!(role_rank("enclosing"), (0, true));
        assert_eq!(role_rank("indirect-caller"), (8, true));
        assert_eq!(role_rank("bogus"), (UNKNOWN_ROLE_RANK, false));
    }

    #[test]
    fn validate_and_unknown_roles() {
        let mut env = minimal();
        assert!(validate(&env).is_ok());
        env.expansions.push(Expansion { role: "zeta".into(), ..Default::default() });
        env.expansions.push(Expansion { role: "zeta".into(), ..Default::default() });
        assert_eq!(unknown_roles(&env), vec!["zeta".to_string()]);
        env.expansions.push(Expansion::default());
        assert_eq!(validate(&env), Err("expansion 2 has no role".into()));
        env.schema_version = 2;
        assert!(validate(&env).is_err());
    }
}
