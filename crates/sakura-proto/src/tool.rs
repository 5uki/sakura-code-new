//! Tool invocation types (stub — filled in Phase 3+).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::identity::ToolUseId;

/// A pending tool invocation. Agents produce these; tool runtimes consume them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInvocation {
    pub id: ToolUseId,
    pub name: String,
    pub args: Value,
}

/// Opaque identifier for an addressable resource (file path, URL, ...).
///
/// Used by the permission pipeline to dedupe approvals across a session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResourceKey(pub String);
