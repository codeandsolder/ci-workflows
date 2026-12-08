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
    pub ignored: String,
    pub doctests: Vec<String>,
}
