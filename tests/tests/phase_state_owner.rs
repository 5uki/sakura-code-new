//! Invariant: `PhaseStateOwner` has exactly one variant, `PipelineEngineOnly`.
//!
//! Enforces `docs/13-implementation-plan.md §2` Done standard #7 and
//! `docs/00-overview.md §14.1`. If a future refactor wants to allow
//! another owner (e.g. `ManualOverride`), it must update this test and
//! consciously accept the architectural implications.

use sakura_proto::invariants::PhaseStateOwner;

/// Exhaustive match — the compiler rejects this test binary if a variant
/// is added. This is the real teeth of the invariant.
fn exhaustive(o: PhaseStateOwner) -> &'static str {
    match o {
        PhaseStateOwner::PipelineEngineOnly => "pipeline_engine_only",
    }
}

#[test]
fn phase_state_owner_has_only_pipeline_engine_only() {
    assert_eq!(
        exhaustive(PhaseStateOwner::PipelineEngineOnly),
        "pipeline_engine_only"
    );
}
