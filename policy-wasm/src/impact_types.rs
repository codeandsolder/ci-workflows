//! Shared transport schema for one authoritative test scope.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Suite {
    pub name: String,
    pub directory: String,
    pub cargo: Vec<String>,
    pub nextest: Vec<String>,
    pub doctests: Option<Vec<String>>,
    pub coverage: bool,
    pub continuous: ProfileMode,
    pub coverage_workspace_root: Option<String>,
    pub timing_seed: Option<String>,
    pub affected: bool,
    pub prune_targets: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct Timing {
    pub binary_id: String,
    pub test_name: String,
    pub seconds: f64,
}

/// Profiling is either ordinary process coverage or continuous subprocess
/// coverage. Retain the boolean caller declaration at the transport boundary.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(from = "bool", into = "bool")]
pub enum ProfileMode {
    Process,
    Continuous,
}
impl From<bool> for ProfileMode {
    fn from(value: bool) -> Self {
        if value {
            Self::Continuous
        } else {
            Self::Process
        }
    }
}
impl From<ProfileMode> for bool {
    fn from(value: ProfileMode) -> Self {
        matches!(value, ProfileMode::Continuous)
    }
}
