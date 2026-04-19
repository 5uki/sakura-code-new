//! `QueryEngine` — single-agent turn loop.
//!
//! Phase 0 stub. Filled in Phase 1 (`EngineConfig` + `AgentEmbedding`
//! consistency check) and Phase 2+ (provider/tool dispatch).
//!
//! **Invariant**: this crate does **not** depend on `sakura-pipeline`,
//! `sakura-task`, `sakura-worktree`, or `sakura-registry`. The pipeline
//! depends on the agent, never the reverse — enforced by
//! `cargo xtask check-dag`.
