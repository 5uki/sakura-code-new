//! Hook event types (stub — filled in Phase 1+).
//!
//! `HookEffect`, `PhaseAdvanceRequest`, `AdvanceReason`, `PhaseObservation`
//! live in [`crate::invariants`] because the enum shape is an invariant.

use serde::{Deserialize, Serialize};

/// The triggering event for a hook invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
    SessionStart,
    SubagentStop,
    Stop,
}
