# Quality Guidelines

> Rust code quality standards for Sakura Code. Hard CI gates, style rules, and the runtime invariants that compile-time-lock the architecture.

---

## Overview

Sakura Code enforces a high quality bar via three layers:

1. **Compile-time** — `clippy::pedantic` + `-D warnings` + four runtime-invariant enums that fail compilation when match arms are incomplete.
2. **CI gates** — every PR must pass the full check matrix; no merge without green.
3. **Runtime invariant tests** — `tests/invariants/` proves architectural rules at runtime.

Target: **Rust 1.82, edition 2024**. MSRV bumps require an RFC and 6-month prior notice ([`docs/12-project-structure.md §16`](../../../docs/12-project-structure.md)).

---

## Hard CI Gates (all must pass)

```bash
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo xtask check-dag                     # crate dependency DAG has no cycles
cargo xtask check-invariants              # four runtime-invariant enum shapes
cargo doc --no-deps --all-features        # no warnings
cargo deny check                          # licenses + advisories + banned deps
cargo xtask size --profile core           # ≤ 15 MB
cargo xtask size --profile default        # ≤ 30 MB
cargo xtask size --profile full           # ≤ 50 MB
```

Any failure blocks merge. No `--allow-dirty`, no skipping checks.

---

## Forbidden Patterns

### No `unwrap()` / `expect()` / `panic!()` in production code

```rust
// BAD
let port = env::var("PORT").unwrap().parse::<u16>().unwrap();
```

Acceptable only with a justification comment:

```rust
// OK — regex is a compile-time constant, never fails
static SLUG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-z0-9-]+$").unwrap());
```

CI checks for regressions via `rg 'unwrap\(\)' crates/ --type rust | rg -v '^\s*//'` — every new hit needs justification.

### No bare `String` errors

All errors MUST go through `thiserror`-derived enums in `src/error.rs`. See [`error-handling.md`](./error-handling.md).

### No cross-crate cycles

`sakura-agent` must NOT depend on `sakura-pipeline`. All cross-boundary types go in `sakura-proto`. Enforced by `cargo xtask check-dag`.

### No business logic in `src/lib.rs`

`lib.rs` is for `pub use` re-exports. Business code goes in dedicated modules.

### No `println!` / `eprintln!` for internal diagnostics

Use `tracing`. See [`logging-guidelines.md`](./logging-guidelines.md).

### No bare version numbers in per-crate `Cargo.toml`

All deps via `[workspace.dependencies]`. Keeps versions aligned.

### No mutation of `task.state.current` outside `sakura-pipeline::state`

Enforced by `tests/invariants/phase_state_owner.rs` AND grep audit:

```bash
rg 'state\.current\s*=' --type rust
# must ONLY match inside crates/sakura-pipeline/src/state.rs
```

### No `#[allow(clippy::...)]` without a comment

```rust
// OK
#[allow(clippy::too_many_arguments)]  // FFI boundary: matches libgit2 signature
pub fn git_init(a: &str, b: &str, c: bool, d: bool, e: bool, f: bool, g: &str, h: &Path) { … }

// NOT OK
#[allow(clippy::too_many_arguments)]
pub fn do_stuff(a: _, b: _, c: _, d: _, e: _, f: _, g: _, h: _) { … }
```

---

## Required Patterns

### Every crate has `src/error.rs` with one `thiserror` enum

See [`error-handling.md`](./error-handling.md).

### Every public type derives `Debug, Clone`

Exception: types holding secrets. Use `secrecy::SecretString`:

```rust
#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub id: String,
    pub api_key: SecretString,  // Debug prints [REDACTED]
}
```

### Every `async fn` returning a `Result` propagates cancellation

```rust
tokio::select! {
    result = provider.chat(req) => result,
    _ = cancel_token.cancelled() => Err(ProviderError::Cancelled),
}
```

### Every hot-path function has a criterion bench

Hot-paths = anything in the turn loop, tool dispatcher, token counter, JSONL writer. Regressions > 10% fail CI.

### Every public type crossing crate boundaries lives in `sakura-proto`

This is structural, not stylistic. See [`directory-structure.md`](./directory-structure.md).

---

## Runtime Invariants (★ architecture-locking)

From [`docs/00-overview.md §14`](../../../docs/00-overview.md). Four Rust enums in `sakura-proto/src/invariants.rs` that the compiler enforces:

| Invariant | Enum | What it guarantees |
|-----------|------|-------------------|
| `PhaseStateOwner` | `enum PhaseStateOwner { PipelineEngineOnly }` | Only `PipelineEngine` can mutate `task.state.current` |
| `TaskSourceOfTruth` | `enum TaskSourceOfTruth { RepoTaskDir }` | `task.json` lives ONLY in main repo, never in worktree |
| `AgentEmbedding` | `enum AgentEmbedding { Standalone, PipelinePhase }` | `PipelinePhase` requires `EngineConfig::pipeline_ctx.is_some()` |
| `HookEffect` | `enum HookEffect { ObserveOnly, RewriteInvocation, RequestPhaseAdvance, EmitObservation, Block }` | Hook `handle()` returns effect values ONLY, no mutable state access |

**How they work** — adding a variant forces every `match` arm in the codebase to be updated (Rust compiler is exhaustive). Tests in `tests/invariants/` assert variant counts. `cargo xtask check-invariants` cross-checks enum shape against doc.

---

## Testing Requirements

### Coverage expectation

| Category | Expectation |
|----------|-------------|
| Every public function in a library crate | ≥ 1 unit test OR 1 integration test |
| Every `thiserror` variant | triggered by ≥ 1 test |
| Every feature gate | compile + run test on both on/off |
| Every runtime invariant | invariant test in `tests/invariants/` |
| Hot-path functions | criterion bench in `benches/` |

### Test categories in `tests/`

```
tests/
├── invariants/                  # compile-time + runtime invariants
│   ├── phase_state_owner.rs
│   ├── task_source_of_truth.rs
│   ├── agent_embedding.rs
│   ├── hook_effect.rs
│   └── crate_dag.rs
├── pipeline/                    # end-to-end pipeline
├── mcp/                         # stdio framing, concurrent requests, OAuth
├── permissions/                 # rules, delegated capability, sandbox guards
├── providers/                   # fallback, role routing, cost
├── session_persistence/         # JSONL + SQLite recovery
├── concurrent/                  # task.json, registry concurrent access
└── e2e/                         # full REPL / SDK / print mode
```

### Proptest for invariant tests

```rust
proptest! {
    #[test]
    fn phase_state_only_advances_forward(
        initial in 0..6u32,
        target in 0..6u32,
    ) {
        let mut state = PipelineState::new_at(initial);
        if target > initial {
            assert!(state.advance(target).is_ok());
        } else {
            assert!(state.advance(target).is_err());  // no backward motion
        }
    }
}
```

### Cancellation tests — `proptest` at random points

```rust
#[tokio::test]
async fn random_cancellation_leaves_no_orphans() {
    proptest! {
        |(cancel_at_ms in 0..500u64)| {
            let cancel = CancellationToken::new();
            let handle = tokio::spawn(run_turn(cancel.clone()));
            tokio::time::sleep(Duration::from_millis(cancel_at_ms)).await;
            cancel.cancel();
            let _ = handle.await;
            assert_no_orphan_tasks();
        }
    }
}
```

---

## Clippy Configuration

`clippy.toml`:

```toml
# Disable pedantic rules that are noisy for our codebase
disallowed-methods = [
    { path = "std::fs::read", reason = "use tokio::fs::read for async context" },
]

# Allowlist specific pedantic lints we want OFF
avoid-breaking-exported-api = false
```

Per-crate `src/lib.rs` top:

```rust
#![warn(clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,  // many of our types are prefixed by module (Phase in phase.rs)
    clippy::missing_errors_doc,       // our thiserror messages are the doc
)]
```

---

## Code Review Checklist

Reviewers MUST check:

- [ ] `cargo fmt` passes
- [ ] `cargo clippy --all-targets --all-features -- -D warnings` passes
- [ ] `cargo test --all-features` passes
- [ ] `cargo xtask check-dag` passes
- [ ] `cargo xtask check-invariants` passes
- [ ] No new `unwrap()` / `expect()` / `panic!()` without a comment
- [ ] No bare `String` errors in public signatures
- [ ] Cross-crate types go through `sakura-proto`
- [ ] `src/lib.rs` is just re-exports
- [ ] New feature flag propagates through dep graph (`cargo xtask size --feature-diff <feat>`)
- [ ] New error variant triggered by a test
- [ ] Secret values wrapped in `SecretString`
- [ ] Tracing spans follow naming conventions (see [`logging-guidelines.md`](./logging-guidelines.md))
- [ ] If touching hot path, criterion bench added and regression < 10%
- [ ] If adding match on a runtime-invariant enum, all variants covered

---

## Binary Size Budgets

From [`docs/12-project-structure.md §14`](../../../docs/12-project-structure.md):

| Profile | Features | Budget | Purpose |
|---------|----------|--------|---------|
| `core` | `--no-default-features` | ≤ 15 MB | minimum viable CLI; single provider, basic tools |
| `default` | default | ≤ 30 MB | typical developer build; pipeline + MCP + sandbox |
| `full` | `--all-features` | ≤ 50 MB | everything including WASM plugins |

`cargo xtask size` runs every CI and fails if budget exceeded by >3% OR a release build exceeds by >10%.

---

## Performance Budgets

From [`docs/00-overview.md §5.1`](../../../docs/00-overview.md):

| Metric | Budget |
|--------|--------|
| Cold start to REPL prompt | ≤ 200 ms |
| Hot start | ≤ 50 ms |
| Time to first token (after submit) | ≤ 250 ms + network RTT |
| Stream throughput (UI rendering) | ≥ 400 tokens/s |
| Ctrl-C to clean exit | ≤ 500 ms |
| Idle REPL RSS | ≤ 60 MB |
| 200-turn session RSS | ≤ 400 MB |
| Pipeline startup (`sakura start` to first agent spawn) | ≤ 1 s |
| Worktree creation | ≤ 2 s |
| Ralph Loop iteration | ≤ 5 s |
| Hook invocation (Rust) | ≤ 1 ms |

Criterion benches verify. CI compares against baseline; > 10% regression fails.

---

## Anti-Patterns (summary)

| Anti-pattern | Why rejected |
|--------------|--------------|
| `.unwrap()` without justification comment | Panics in production |
| `panic!()` on user input | Should be `Err`, not crash |
| `String` as error type | No pattern match, no chain |
| Cross-crate cycle | Breaks DAG, fails `check-dag` |
| Business logic in `src/lib.rs` | `lib.rs` is an index |
| Hard-coded version in per-crate Cargo.toml | Bypasses workspace pinning |
| `task.state.current = ...` outside pipeline engine | Breaks `PhaseStateOwner::PipelineEngineOnly` |
| `#[allow(...)]` without reason | Bypasses lint with no accountability |
| `println!` for internal logs | Use `tracing` |
| Mutating secrets into `Debug`/`Display` output | Credential leak |
| Skipping `fsync` before `rename` | Crash-unsafe writes |
| Binary size over budget | Ships bloated binary |

---

## Related Docs

- [`docs/00-overview.md §10`](../../../docs/00-overview.md) — development principles
- [`docs/00-overview.md §14`](../../../docs/00-overview.md) — runtime invariants
- [`docs/13-implementation-plan.md`](../../../docs/13-implementation-plan.md) — Done standards per phase
- [`error-handling.md`](./error-handling.md) — error rules
- [`logging-guidelines.md`](./logging-guidelines.md) — tracing rules
- [`directory-structure.md`](./directory-structure.md) — layout rules
