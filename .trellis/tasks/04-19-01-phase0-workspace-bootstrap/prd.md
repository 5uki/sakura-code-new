# Phase 0 — Cargo Workspace Bootstrap

> Authoritative source: [`docs/13-implementation-plan.md §2`](../../../docs/13-implementation-plan.md) (Phase 0 scope) and [`docs/13-implementation-plan.md §22.1`](../../../docs/13-implementation-plan.md) (per-sub-task estimates + owners).

---

## Goal

Stand up the Cargo workspace skeleton for Sakura Code. **No business logic.** Every crate compiles; all CI gates are green; the four runtime invariant enums exist in `sakura-proto`; `xtask` can check DAG acyclicity and invariant shape.

This is the foundation every subsequent phase builds on. If Phase 0 is wrong, everything downstream is wrong.

---

## Scope (in)

Per [`docs/13-implementation-plan.md §2`](../../../docs/13-implementation-plan.md):

1. **Workspace manifest** — root `Cargo.toml` with full member list and `[workspace.dependencies]` (see `docs/12-project-structure.md §2`).
2. **30 crate skeletons** under `crates/` — each with a minimal `Cargo.toml` and `src/lib.rs` (empty or thin `pub use`). List from `docs/12-project-structure.md §1`.
3. **`sakura-proto` stubs**:
   - `invariants.rs` — four runtime invariant enums: `PhaseStateOwner`, `TaskSourceOfTruth`, `AgentEmbedding`, `HookEffect` (from `docs/00-overview.md §14`).
   - `identity.rs` — `SessionId`, `TurnId`, `MessageIdx`, `ToolUseId`, `TaskId` newtypes.
   - `phase.rs` — `Phase` (6 variants), `AgentRole` (7 variants), `ModelRole` enums (declarations only, no `impl`).
   - `event.rs` — `SessionEvent` all variants stubbed out (unit variants or empty structs).
   - Other module stubs (`message`, `hook`, `scope`, `permission`, `side_effect`, `tool`, `provider`, `error`) — present but can be empty modules.
4. **`sakura-util`** — basic leaf helpers (path utilities, slug generation stub, retry-backoff placeholder). Minimal.
5. **`sakura-config`**:
   - `paths::expand_path` — full implementation per `docs/11-cli-config.md §9.6`.
   - TOML loading skeleton (`Config::builtin` + `merge` scaffold).
6. **`sakura-cli`**:
   - `main.rs` + clap `Parser` derived from `docs/11-cli-config.md §13` (every subcommand returns `unimplemented!()`).
7. **`xtask`** — stub subcommands: `build`, `check`, `check-dag`, `check-invariants`, `size`. `check-dag` must actually run (parse `cargo metadata` and fail on cycles). `check-invariants` must validate the four enum variant counts.
8. **Tooling configs**:
   - `rust-toolchain.toml` (MSRV 1.82, edition 2024 opt-in).
   - `rustfmt.toml`.
   - `clippy.toml` (pedantic allowlist).
   - `deny.toml` (licenses + advisories + banned deps).
   - `.gitignore`.
9. **CI** — `.github/workflows/check.yml`, `test.yml`, `release.yml` skeleton (see `docs/12-project-structure.md §9`).
10. **Tests** — `tests/invariants/phase_enum_shape.rs` and `tests/invariants/phase_state_owner.rs` stubs that assert variant counts.

## Scope (out)

- Any real agent loop code (Phase 1+).
- Any real pipeline engine (Phase 1+).
- Any provider HTTP clients (Phase 2).
- Any tool implementations (Phase 3).
- Real TUI rendering (Phase 8).
- All phase-0.5-and-later business logic.

---

## Requirements (Done standards — all must pass)

From [`docs/13-implementation-plan.md §2 "Done 标准"`](../../../docs/13-implementation-plan.md):

| # | Standard | Type | Check command |
|---|---|---|---|
| 1 | `cargo check --all-targets` succeeds | demo | `cargo check --all-targets` |
| 2 | `cargo fmt --check` passes | demo | `cargo fmt --all -- --check` |
| 3 | `cargo clippy --all-targets --all-features -- -D warnings` passes | demo | `cargo clippy --all-targets --all-features -- -D warnings` |
| 4 | CI green (all matrix combinations) | demo | GitHub Actions |
| 5 | `cargo xtask check-dag` — no cycles | invariant | `cargo xtask check-dag` |
| 6 | `Phase` enum has exactly 6 variants, `AgentRole` has exactly 7 | invariant | `tests/invariants/phase_enum_shape.rs` |
| 7 | `PhaseStateOwner` has only `PipelineEngineOnly` | invariant | `tests/invariants/phase_state_owner.rs` |
| 8 | `cargo doc --no-deps --all-features` with zero warnings | demo | `cargo doc --no-deps --all-features` |
| 9 | Core-profile binary ≤ 15 MB (musl) | demo | `cargo xtask size --profile core` |

All nine must pass. Failing any one blocks Phase 1.

---

## Acceptance Criteria

- [ ] Workspace manifest with all crates listed, `resolver = "2"`, MSRV 1.82, edition 2024
- [ ] All 30 crate directories exist under `crates/` (+ `xtask/`, + `crates-wasm/sakura-plugin-sdk/` excluded from main workspace)
- [ ] `sakura-proto/src/invariants.rs` contains all four enums with the exact variant shape from `docs/00-overview.md §14`
- [ ] `sakura-proto/src/phase.rs` has `Phase` (6 variants) and `AgentRole` (7 variants) declared
- [ ] `sakura-config::paths::expand_path` implemented and unit-tested
- [ ] `sakura-cli` clap Parser compiles; all subcommand handlers are `unimplemented!()`
- [ ] `cargo xtask check-dag` runs and exits 0 on current DAG
- [ ] `cargo xtask check-invariants` runs and validates enum shapes
- [ ] `cargo xtask size --profile core` reports actual binary size
- [ ] `rustfmt.toml`, `clippy.toml`, `deny.toml`, `rust-toolchain.toml` all present and respected
- [ ] CI workflow files exist under `.github/workflows/`
- [ ] `tests/invariants/` has at least two placeholder tests that pass
- [ ] All nine Done standards pass locally

---

## Technical Notes

### Dependency direction (frozen, enforced at CI)

```
sakura-cli → sakura-pipeline → sakura-agent → sakura-provider / sakura-tool / ...
                                ↓
                          sakura-proto (leaf)
                          sakura-util  (leaf)
```

`sakura-agent` **must not** depend on `sakura-pipeline`, `sakura-task`, `sakura-worktree`, `sakura-registry`. `cargo xtask check-dag` enforces this. Full DAG: `docs/12-project-structure.md §3`.

### Runtime invariants (`sakura-proto/src/invariants.rs`)

Exact shape from `docs/00-overview.md §14`:

```rust
pub enum PhaseStateOwner { PipelineEngineOnly }
pub enum TaskSourceOfTruth { RepoTaskDir }
pub enum AgentEmbedding { Interactive, PipelinePhase }
pub enum HookEffect {
    ObserveOnly,
    RewriteInvocation(ToolInvocation),
    RequestPhaseAdvance(PhaseAdvanceRequest),
    EmitObservation(PhaseObservation),
    Block(String),
}
```

Note: `docs/00-overview.md §14.3` lists `AgentEmbedding::Interactive` + `::PipelinePhase` whereas `docs/12-project-structure.md §6.1` lists `::Standalone` + `::PipelinePhase`. **Resolution** — use `Interactive + PipelinePhase` (matches `00-overview.md` which is the higher-authority doc). Cross-reference updates can happen later via ADR if needed.

### MSRV + edition

- Rust 1.82 stable (opts into edition 2024).
- `rust-toolchain.toml` pins stable.
- Never use unstable feature gates; bumping MSRV requires an RFC per `docs/12-project-structure.md §16`.

### Tests directory layout

```
tests/
├── invariants/
│   ├── phase_enum_shape.rs    # Phase has 6 variants, AgentRole has 7
│   ├── phase_state_owner.rs   # PhaseStateOwner has only PipelineEngineOnly
│   ├── task_source_of_truth.rs  # stub — filled in Phase 1
│   ├── agent_embedding.rs       # stub — filled in Phase 1
│   └── hook_effect.rs           # stub — filled in Phase 1
└── ...
```

### Time budget

[`docs/13-implementation-plan.md §22.1`](../../../docs/13-implementation-plan.md) estimates **2 weeks** (10 working days) for Phase 0 in steady-state. An AI-assisted implementation should produce the skeleton in one working session; real Done standard verification (CI green, size budget met) may require a follow-up iteration.

### Go/No-go decision (after Phase 0)

[`docs/13-implementation-plan.md §2`](../../../docs/13-implementation-plan.md):

- All Done standards pass → continue to Phase 1.
- CI has any flake → must fix before advancing.
- `cargo xtask check-dag` reports cycle → blocker; find and fix.

---

## References

- [`docs/13-implementation-plan.md §2`](../../../docs/13-implementation-plan.md) — Phase 0 scope + Done standards + risks
- [`docs/13-implementation-plan.md §22.1`](../../../docs/13-implementation-plan.md) — sub-task breakdown
- [`docs/12-project-structure.md §1-§3`](../../../docs/12-project-structure.md) — workspace layout + full root `Cargo.toml` + DAG
- [`docs/00-overview.md §14`](../../../docs/00-overview.md) — runtime invariant enum definitions
- [`docs/11-cli-config.md §13`](../../../docs/11-cli-config.md) — clap Parser definition
- [`docs/11-cli-config.md §9.6`](../../../docs/11-cli-config.md) — `expand_path` rules
- [`.trellis/spec/backend/`](../../spec/backend/index.md) — Rust guidelines filled in Task `00-bootstrap-guidelines`
