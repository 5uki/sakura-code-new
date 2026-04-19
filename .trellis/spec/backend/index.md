# Backend Development Guidelines (Rust Core)

> Best practices for Rust core development in Sakura Code.
>
> **Scope** — everything under `crates/` except `sakura-tui` (the TUI crate has its own guidelines under `frontend/`). This covers the agent loop, pipeline engine, tool system, providers, MCP, session/memory, permissions, and hooks.

---

## Overview

Sakura Code is Rust 1.82, edition 2024, a Cargo workspace with ~30 crates. The architecture rests on four runtime invariants ([`docs/00-overview.md §14`](../../../docs/00-overview.md)) that are compile-time-locked via enums in `sakura-proto/src/invariants.rs`.

**Before implementing anything**, consult [`docs/13-implementation-plan.md`](../../../docs/13-implementation-plan.md) for the phase you're in, its Done standards, and the crates it touches.

---

## Pre-Development Checklist

Read these before touching code:

| If you're working on... | Read |
|-------------------------|------|
| Any crate | [`directory-structure.md`](./directory-structure.md) — Cargo workspace layout, DAG rules |
| Any public API | [`error-handling.md`](./error-handling.md) — `thiserror` / `anyhow` patterns |
| Any I/O or long operation | [`logging-guidelines.md`](./logging-guidelines.md) — `tracing` spans + fields |
| Session / task / registry / worktree | [`database-guidelines.md`](./database-guidelines.md) — storage rules, locking, invariants |
| Any Rust file | [`quality-guidelines.md`](./quality-guidelines.md) — CI gates, forbidden patterns, runtime invariants |

Cross-cutting: the **four runtime invariants** in [`quality-guidelines.md`](./quality-guidelines.md#runtime-invariants) (`PhaseStateOwner`, `TaskSourceOfTruth`, `AgentEmbedding`, `HookEffect`) apply everywhere.

---

## Guidelines Index

| Guide | Description | Status |
|-------|-------------|--------|
| [Directory Structure](./directory-structure.md) | Cargo workspace layout, crate DAG, per-crate internal layout, naming | Filled (Sakura-specific) |
| [Storage & Persistence](./database-guidelines.md) | JSONL sessions, SQLite FTS5 index, `TaskStore` with fs2 locks, worktree copy strategies — **no ORM/SQL**, this file is named `database-guidelines.md` for Trellis command compatibility | Filled (Sakura-specific) |
| [Error Handling](./error-handling.md) | `thiserror` in libs, `anyhow` in CLI, cancellation, no `unwrap` | Filled (Sakura-specific) |
| [Logging Guidelines](./logging-guidelines.md) | `tracing` spans, required span coverage table, secret redaction | Filled (Sakura-specific) |
| [Quality Guidelines](./quality-guidelines.md) | CI gates, forbidden patterns, runtime invariants, test strategy, size & perf budgets | Filled (Sakura-specific) |

---

## Key Architectural Rules (Always Apply)

1. **Crate DAG is frozen** — `sakura-cli → sakura-pipeline → sakura-agent`. Never reverse. `sakura-agent` does NOT depend on `sakura-pipeline`, `sakura-task`, `sakura-worktree`, or `sakura-registry`. Cross-boundary types live in `sakura-proto` (leaf).
2. **Phase state ownership** — only `PipelineEngine` may mutate `task.state.current`, enforced by `PhaseStateOwner::PipelineEngineOnly` in the `TaskStore::update` signature.
3. **Task source of truth** — `task.json` lives ONLY in the main repo. Worktrees use `.current-task-ref`.
4. **Hooks are effect producers** — `RustHook::handle()` returns `HookEffect`, never mutates state directly.
5. **No `unwrap()` / `panic!()`** in production code without a justifying comment.
6. **Every public type crossing crate boundaries** lives in `sakura-proto`.

---

## Authoritative Sources

When these guidelines disagree with `docs/`, the `docs/` directory wins and this guide must be updated:

- [`docs/00-overview.md`](../../../docs/00-overview.md) — architecture, runtime invariants (§14), performance/security budgets
- [`docs/12-project-structure.md`](../../../docs/12-project-structure.md) — workspace layout, DAG, feature matrix, size budgets
- [`docs/13-implementation-plan.md`](../../../docs/13-implementation-plan.md) — phase plan, Done standards, per-phase invariant tests
- [`docs/01-agent-loop.md`](../../../docs/01-agent-loop.md) through [`docs/11-cli-config.md`](../../../docs/11-cli-config.md) — per-subsystem design

---

**Language**: All documentation is written in **English**.
