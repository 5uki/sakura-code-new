//! Permission-pipeline types (stub — filled in Phase 3+).

use serde::{Deserialize, Serialize};

use crate::scope::Scope;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionSubject {
    User,
    Agent,
    Task,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub subject: PermissionSubject,
    pub scope: Scope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    Allow,
    Deny,
    Ask,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegatedCapability {
    pub scope: DelegatedScope,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DelegatedScope {
    pub note: String,
}
