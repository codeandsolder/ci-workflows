//! Typed contract shared between the WASI suite planner and native executor.
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct StrictScope {
    pub name: String,
    pub directory: String,
    pub cargo: Vec<String>,
    pub panics: bool,
    pub dependency_quality: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PlainScope {
    pub name: String,
    pub directory: String,
    pub cargo: Vec<String>,
    pub profile: String,
    pub ignored: String,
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
