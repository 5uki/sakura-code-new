//! `PipelineEngine` — the canonical 6-phase state machine.
//!
//! Phase 0 stub. Filled in Phase 1 (state + engine + hook_effect) and
//! Phase 9 (runner + prompt templates + Ralph integration).
//!
//! **Invariant**: `PipelineEngine` is the only writer of `task.current_phase`
//! (see `PhaseStateOwner::PipelineEngineOnly`).
