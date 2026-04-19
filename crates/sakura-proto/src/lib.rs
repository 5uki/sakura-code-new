//! Sakura Code wire types and runtime invariants.
//!
//! This is the **leaf crate** of the Sakura Code workspace — it depends on no
//! other `sakura-*` crate. Any type that crosses a crate boundary lives here.
//!
//! See [`invariants`] for the four compile-time invariant enums that enforce
//! the architectural rules laid out in `docs/00-overview.md §14`.

pub mod error;
pub mod event;
pub mod hook;
pub mod identity;
pub mod invariants;
pub mod message;
pub mod permission;
pub mod phase;
pub mod provider;
pub mod scope;
pub mod side_effect;
pub mod tool;

pub use error::ProtoError;
pub use identity::{MessageIdx, SessionId, TaskId, ToolUseId, TurnId};
pub use invariants::{
    AdvanceReason, AgentEmbedding, HookEffect, PhaseAdvanceRequest, PhaseObservation,
    PhaseStateOwner, TaskSourceOfTruth,
};
pub use phase::{AgentRole, ModelRole, Phase};
