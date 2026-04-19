//! Runtime invariants enforced at compile time.
//!
//! These four enums are the **constitution** of the Sakura Code runtime
//! (`docs/00-overview.md §14`). Any change here must propagate to all
//! `match` arms that cover them, via the Rust compiler.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::phase::{AgentRole, Phase};
use crate::tool::ToolInvocation;

/// Who is authorised to write `task.state.current_phase`.
///
/// Only one variant today — but keeping this as an `enum` (rather than a
/// unit struct) forces every future addition to update every `match` arm,
/// which is exactly the kind of global review we want for a state-owner
/// change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PhaseStateOwner {
    /// Only `sakura_pipeline::PipelineEngine` may write `current_phase`.
    PipelineEngineOnly,
}

/// Authoritative location of `task.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TaskSourceOfTruth {
    /// The main repo's `.sakura/tasks/<dir>/task.json`.
    RepoTaskDir,
}

/// Embedding mode for a `QueryEngine` instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentEmbedding {
    /// REPL / one-shot mode. `pipeline_ctx` is `None`.
    Interactive,
    /// A phase inside a pipeline run. `pipeline_ctx` **must** be `Some`.
    PipelinePhase,
}

/// Effect produced by a hook invocation.
///
/// Hooks never mutate state directly — they return one of these values,
/// and the pipeline engine (or agent loop) decides what to do. This is
/// what enforces [`PhaseStateOwner::PipelineEngineOnly`] for hook-driven
/// phase changes.
#[derive(Debug, Clone)]
pub enum HookEffect {
    /// Read-only observation; no state change.
    ObserveOnly,
    /// Replace the tool invocation (args, prompt, etc.) before execution.
    RewriteInvocation(ToolInvocation),
    /// Ask the pipeline engine to advance to a new phase.
    RequestPhaseAdvance(PhaseAdvanceRequest),
    /// Emit a phase observation event for tracing / UI.
    EmitObservation(PhaseObservation),
    /// Block the current operation with a reason string.
    Block(String),
}

/// A hook's request to advance to a new phase.
#[derive(Debug, Clone)]
pub struct PhaseAdvanceRequest {
    pub task_dir: PathBuf,
    pub new_phase: Phase,
    pub reason: AdvanceReason,
}

/// Why a phase advance was requested.
#[derive(Debug, Clone)]
pub enum AdvanceReason {
    /// An AI invoked a sub-agent tool (e.g. `Task(implement)`).
    SubagentInvoked(AgentRole),
    /// The user issued an explicit advance command.
    UserCommand,
    /// A script-phase finished running.
    ScriptPhaseCompleted,
}

/// An observation about the current phase, emitted for tracing / UI.
#[derive(Debug, Clone)]
pub enum PhaseObservation {
    /// The Ralph loop hit its max-iteration cap.
    RalphMaxReached,
    /// A memory file was loaded (path as string).
    MemoryLoaded(String),
    /// A session-start hook injected context (short description).
    SessionStartContext(String),
}
