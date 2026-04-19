//! Invariant: `Phase` has exactly 6 variants; `AgentRole` has exactly 7.
//!
//! Enforces `docs/13-implementation-plan.md §2` Done standard #6.
//! Any addition/removal of a variant must update this test — which will
//! force the PR author to consider whether the change is architecturally
//! intended.

use sakura_proto::phase::{AgentRole, Phase};

/// Exhaustive match — the compiler rejects if a variant is added or
/// removed, which is the real teeth of the invariant.
fn phase_exhaustive(p: Phase) -> u32 {
    match p {
        Phase::Research => 1,
        Phase::Plan => 2,
        Phase::Implement => 3,
        Phase::Check => 4,
        Phase::Finish => 5,
        Phase::CreatePr => 6,
    }
}

/// Exhaustive match for `AgentRole`. Same rationale as `phase_exhaustive`.
fn agent_role_exhaustive(r: AgentRole) -> u8 {
    match r {
        AgentRole::Research => 0,
        AgentRole::Plan => 1,
        AgentRole::Implement => 2,
        AgentRole::Check => 3,
        AgentRole::Debug => 4,
        AgentRole::Finish => 5,
        AgentRole::Script => 6,
    }
}

#[test]
fn phase_has_six_variants() {
    let all = [
        Phase::Research,
        Phase::Plan,
        Phase::Implement,
        Phase::Check,
        Phase::Finish,
        Phase::CreatePr,
    ];
    assert_eq!(all.len(), 6, "Phase must have exactly 6 variants");

    let mut indices: Vec<u32> = all.iter().map(|p| phase_exhaustive(*p)).collect();
    indices.sort_unstable();
    assert_eq!(
        indices,
        vec![1, 2, 3, 4, 5, 6],
        "phase indices must cover 1..=6 exactly"
    );

    // Sanity: Phase::index() agrees with the exhaustive map.
    for p in all {
        assert_eq!(p.index(), phase_exhaustive(p));
    }
}

#[test]
fn agent_role_has_seven_variants() {
    let all = [
        AgentRole::Research,
        AgentRole::Plan,
        AgentRole::Implement,
        AgentRole::Check,
        AgentRole::Debug,
        AgentRole::Finish,
        AgentRole::Script,
    ];
    assert_eq!(all.len(), 7, "AgentRole must have exactly 7 variants");

    let mut tags: Vec<u8> = all.iter().map(|r| agent_role_exhaustive(*r)).collect();
    tags.sort_unstable();
    assert_eq!(tags, vec![0, 1, 2, 3, 4, 5, 6]);

    for r in all {
        assert!(!r.canonical_name().is_empty());
    }
}
