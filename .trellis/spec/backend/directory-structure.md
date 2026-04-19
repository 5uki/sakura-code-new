# Directory Structure (Rust Core Crates)

> **Scope** — This document covers the Rust core crates (everything under `crates/` **except** `sakura-tui`). TUI-specific layout lives in `frontend/directory-structure.md`. Authoritative source: [`docs/12-project-structure.md`](../../../docs/12-project-structure.md).

---

## Overview

Sakura Code is a **Cargo workspace** with 30 crates. The dependency graph is **strictly unidirectional**:

```
sakura-cli → sakura-pipeline → sakura-agent → sakura-tool / sakura-provider / ...
                                ↓
                          sakura-proto (leaf — cross-boundary types)
                          sakura-util  (leaf — utilities)
```

**Critical invariant** — `sakura-agent` NEVER depends on `sakura-pipeline`, `sakura-task`, `sakura-worktree`, or `sakura-registry`. Data crosses the boundary via `sakura-proto` only. `cargo xtask check-dag` enforces this in CI.

---

## Workspace Layout

```
sakura-code/
├── Cargo.toml                    # workspace manifest (resolver = "2")
├── rust-toolchain.toml           # MSRV 1.82, edition 2024
├── rustfmt.toml
├── clippy.toml                   # pedantic allowlist
├── deny.toml                     # cargo-deny config
├── crates/
│   ├── sakura-cli/               # bin target (`sakura`)
│   ├── sakura-tui/               # ratatui frontend (see frontend/ spec)
│   ├── sakura-sdk/               # NDJSON SDK
│   ├── sakura-pipeline/          # ★ phase pipeline engine
│   ├── sakura-agent/             # QueryEngine, turn loop
│   ├── sakura-provider/          # ModelProvider trait
│   ├── sakura-provider-{anthropic,openai,gemini,ollama,openrouter}/
│   ├── sakura-tool/              # Tool trait + Registry
│   ├── sakura-tools-{fs,shell,web,agent,util}/
│   ├── sakura-permission/
│   ├── sakura-context/           # compression, token counting, memory
│   ├── sakura-mcp/               # MCP client (LSP-style framing)
│   ├── sakura-plugin/            # plugin loader (WASM)
│   ├── sakura-skill/             # Skill loader
│   ├── sakura-session/           # JSONL + SQLite + recovery
│   ├── sakura-hook/              # Hook, ContextInjector, Verifier (unified RustHook)
│   ├── sakura-sandbox/           # OS sandbox wrapper
│   ├── sakura-config/            # TOML config + profile + path expansion
│   ├── sakura-proto/             # ★ wire types + runtime invariant enums (LEAF)
│   ├── sakura-util/              # pure utilities (LEAF)
│   ├── sakura-test-harness/      # test helpers
│   ├── sakura-worktree/          # git2 worktree CRUD + copy strategies
│   ├── sakura-registry/          # agent registry (fs2 lock + notify watch)
│   └── sakura-task/              # Task / ContextManifest / TaskStore
├── crates-wasm/
│   └── sakura-plugin-sdk/        # separate workspace — wasm32-wasi target
├── xtask/                        # cargo xtask (check-dag, size, check-invariants)
├── benches/                      # cross-crate benchmarks
├── tests/
│   ├── invariants/               # ★ runtime invariant tests (see docs/00 §14)
│   │   ├── phase_state_owner.rs
│   │   ├── task_source_of_truth.rs
│   │   ├── agent_embedding.rs
│   │   └── hook_effect.rs
│   ├── pipeline/
│   ├── mcp/
│   ├── permissions/
│   └── e2e/
└── docs/                         # design documents (authoritative)
```

---

## Per-Crate Internal Layout

Each crate follows the same convention:

```
crates/<name>/
├── Cargo.toml
├── src/
│   ├── lib.rs              # re-exports + prelude ONLY (no business logic unless crate < 200 lines)
│   ├── error.rs            # thiserror-derived error type
│   ├── <feature>.rs        # one file per logical component
│   └── <trait>.rs          # trait + struct typically in separate files
├── tests/                  # integration tests
└── benches/                # if hot-path
```

### Example — `sakura-pipeline/`

```
crates/sakura-pipeline/src/
├── lib.rs                  # pub use + prelude
├── phase.rs                # Phase enum + index/agent_role/timeout impls
├── def.rs                  # PipelineDef + PhaseEntry + default_linear
├── state.rs                # PipelineState + advance + mark_completed
├── engine.rs               # PipelineEngine (main loop + run_to_completion)
├── runner.rs               # PhaseRunner (wraps QueryEngine + emits phase events)
├── agent_factory.rs        # AgentFactory trait + DefaultAgentFactory
├── hook_effect.rs          # process_hook_effect (consumes HookEffect::RequestPhaseAdvance)
├── context.rs              # PipelineContext (re-exported from sakura-proto)
├── snapshot.rs             # PipelineUiSnapshot (for TUI)
└── error.rs
```

### Example — `sakura-proto/src/`

```
crates/sakura-proto/src/
├── lib.rs
├── invariants.rs           # ★ PhaseStateOwner, TaskSourceOfTruth, AgentEmbedding, HookEffect
├── identity.rs             # SessionId, TurnId, MessageIdx, ToolUseId, TaskId
├── message.rs              # Message, Role, Content, MessageContent
├── event.rs                # SessionEvent (all variants)
├── phase.rs                # Phase / AgentRole / ModelRole
├── pipeline.rs             # PipelineContext (pure data, no orchestration)
├── hook.rs                 # HookEvent, HookEffect, PhaseAdvanceRequest
├── scope.rs                # Scope, PathSet, NetworkPolicy, ShellPolicy
├── permission.rs           # PermissionSubject, PermissionRequest, DelegatedCapability
├── side_effect.rs          # SideEffects (incl. Delegated), RiskClass
├── tool.rs                 # ToolInvocation, ResourceKey
├── error.rs
└── provider.rs             # ChatRequest, ChatEvent, Usage, CostDelta
```

---

## File Conventions

- **`src/lib.rs`** — re-exports + prelude only. Business logic belongs in dedicated files. Exception: crates under 200 lines may inline.
- **File size cap** — ≤ 500 lines per file. Split when exceeded.
- **Errors** — every crate has `src/error.rs` with `thiserror::Error`-derived type. See [`error-handling.md`](./error-handling.md).
- **Trait vs impl** — put `trait Tool` in `tool.rs` and `struct Read` in `read.rs`. Don't mix.
- **Cross-crate public types** — must live in `sakura-proto`. Any type exposed across crate boundaries goes there.
- **Tests** — integration tests in `tests/<crate>/<feature>.rs`; unit tests colocated as `#[cfg(test)] mod tests`.

---

## `Cargo.toml` Template (per crate)

```toml
[package]
name = "sakura-<module>"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true

[dependencies]
# workspace deps only — never bare versions
serde.workspace = true
thiserror.workspace = true
tokio = { workspace = true, features = ["sync", "rt"] }

# local deps — always go through sakura-proto for cross-crate types
sakura-proto.workspace = true
sakura-util.workspace = true

[dev-dependencies]
sakura-test-harness.workspace = true
tempfile.workspace = true

[features]
default = []
# Feature flags propagate down the dependency graph.
# See docs/12-project-structure.md §15 for feature matrix.
```

**Never** put bare version numbers in per-crate `Cargo.toml`. All deps go through `[workspace.dependencies]`.

---

## Naming Conventions

| Thing | Convention | Example |
|-------|-----------|---------|
| Crate | `sakura-<module>` kebab-case | `sakura-pipeline`, `sakura-tools-fs` |
| Module / file | `snake_case.rs` | `hook_effect.rs`, `stream_multiplexer.rs` |
| Type (struct, enum, trait) | `PascalCase` | `PipelineEngine`, `RustHook` |
| Function / method | `snake_case` | `run_to_completion`, `advance` |
| Constant | `SCREAMING_SNAKE_CASE` | `MAX_RALPH_ITERATIONS` |
| Generic type param | single uppercase, or `PascalCase` descriptive | `T`, `E`, `Provider` |
| Feature flag | kebab-case | `pipeline-hooks`, `plugin-wasm` |

**Submodule tool crates** — use `sakura-tools-<category>` (plural `tools`), not `sakura-tool-fs`. The singular `sakura-tool` is the trait crate.

---

## Anti-Patterns

### Do NOT: put cross-crate types outside `sakura-proto`

```rust
// BAD — sakura-pipeline defines PipelineContext; sakura-agent wants to read it
// but importing sakura-pipeline creates a cycle.

// crates/sakura-pipeline/src/context.rs
pub struct PipelineContext { ... }  // ← wrong crate

// crates/sakura-agent/src/engine_config.rs
use sakura_pipeline::PipelineContext;  // ← CYCLE: pipeline → agent → pipeline
```

```rust
// GOOD — define in sakura-proto (leaf crate), both can import.

// crates/sakura-proto/src/pipeline.rs
pub struct PipelineContext { ... }

// Both sakura-pipeline and sakura-agent: use sakura_proto::PipelineContext;
```

### Do NOT: add `sakura-pipeline` as a dependency of `sakura-agent`

`cargo xtask check-dag` fails if `sakura-agent/Cargo.toml` contains `sakura-pipeline.workspace = true`. The agent only receives `Option<Arc<PipelineContext>>` via `EngineConfig`, and `PipelineContext` comes from `sakura-proto`.

### Do NOT: use bare version numbers in per-crate `Cargo.toml`

```toml
# BAD
[dependencies]
tokio = "1.40"  # ← bypasses workspace version pinning
```

```toml
# GOOD
[dependencies]
tokio = { workspace = true, features = ["sync", "rt"] }
```

### Do NOT: put business logic in `src/lib.rs`

`lib.rs` is for `pub use` statements and the prelude. Business logic goes in dedicated files named after the concept.

---

## Related Docs

- [`docs/00-overview.md §4.1`](../../../docs/00-overview.md) — crate topology (authoritative)
- [`docs/12-project-structure.md §3`](../../../docs/12-project-structure.md) — DAG (authoritative, locked)
- [`docs/12-project-structure.md §13`](../../../docs/12-project-structure.md) — crate evolution / thin re-export strategy
- [`error-handling.md`](./error-handling.md) — per-crate `error.rs` pattern
- [`quality-guidelines.md`](./quality-guidelines.md) — CI checks including `check-dag`
