//! Side-effect taxonomy (stub — filled in Phase 3+).

use serde::{Deserialize, Serialize};

use crate::permission::DelegatedScope;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    None,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SideEffects {
    ReadOnly,
    FsWrite,
    NetworkCall,
    ShellExec,
    Delegated(DelegatedScope),
}
