//! Session events, emitted by the agent loop and consumed by UI / persistence.
//!
//! Phase 0 only declares the variants; full payload types are filled in by
//! Phase 1+.

use serde::{Deserialize, Serialize};

use crate::identity::{SessionId, ToolUseId, TurnId};
use crate::phase::Phase;

/// A single event in the session event stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionEvent {
    SessionStarted { session_id: SessionId },
    TurnStarted { turn_id: TurnId },
    TurnFinished { turn_id: TurnId },
    ToolStarted { tool_use_id: ToolUseId },
    ToolFinished { tool_use_id: ToolUseId },
    PhaseStarted { phase: Phase },
    PhaseFinished { phase: Phase },
    SessionEnded { session_id: SessionId },
}
