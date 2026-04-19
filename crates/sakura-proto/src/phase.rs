//! Pipeline phase + agent role + model role enums.
//!
//! See `docs/07-multi-agent.md §5.3` for the authoritative definitions.

use serde::{Deserialize, Serialize};

/// The six canonical pipeline phases, executed strictly in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Research,
    Plan,
    Implement,
    Check,
    Finish,
    CreatePr,
}

impl Phase {
    #[must_use]
    pub fn index(self) -> u32 {
        match self {
            Phase::Research => 1,
            Phase::Plan => 2,
            Phase::Implement => 3,
            Phase::Check => 4,
            Phase::Finish => 5,
            Phase::CreatePr => 6,
        }
    }

    #[must_use]
    pub fn agent_role(self) -> AgentRole {
        match self {
            Phase::Research => AgentRole::Research,
            Phase::Plan => AgentRole::Plan,
            Phase::Implement => AgentRole::Implement,
            Phase::Check => AgentRole::Check,
            Phase::Finish => AgentRole::Finish,
            Phase::CreatePr => AgentRole::Script,
        }
    }
}

/// Canonical agent roles. Seven variants, matching `docs/13 §2`.
///
/// Note: `Debug` is used only inside the Ralph loop during `Check` phase;
/// it is not itself a canonical phase. `Script` covers phases that have
/// no AI component (e.g. `CreatePr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Research,
    Plan,
    Implement,
    Check,
    Debug,
    Finish,
    Script,
}

impl AgentRole {
    #[must_use]
    pub fn canonical_name(self) -> &'static str {
        match self {
            AgentRole::Research => "research",
            AgentRole::Plan => "plan",
            AgentRole::Implement => "implement",
            AgentRole::Check => "check",
            AgentRole::Debug => "debug",
            AgentRole::Finish => "finish",
            AgentRole::Script => "script",
        }
    }
}

/// Per-role model slots. Each role can be bound to a different provider/model.
///
/// See `docs/02-model-providers.md` and `docs/01-agent-loop.md` for the
/// routing logic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Plan,
    Main,
    Implement,
    Verify,
    Finish,
    Research,
    Debug,
    Advisor,
    HaikuSummary,
}
