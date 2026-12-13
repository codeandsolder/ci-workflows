//! Typed contract shared between the WASI suite planner and native executor.
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct StrictScope {
    pub name: String,
    pub directory: String,
    pub cargo: Vec<String>,
    pub profile: Option<String>,
    pub panics: bool,
    pub dependency_quality: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunMode {
    Ordinary,
    Ignored,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PlainRun {
    pub name: String,
    pub mode: RunMode,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub launcher: Vec<String>,
    #[serde(default)]
    pub test_threads: Option<u32>,
}

impl PlainRun {
    pub fn ordinary() -> Self {
        Self {
            name: "ordinary".into(),
            mode: RunMode::Ordinary,
            filter: String::new(),
            launcher: Vec::new(),
            test_threads: None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PlainScope {
    pub name: String,
    pub directory: String,
    pub cargo: Vec<String>,
    pub profile: String,
    pub runs: Vec<PlainRun>,
    pub doctests: Vec<String>,
}

/// Artifact namespaces and scope names share this filesystem-safe identity.
pub fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
