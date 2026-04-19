# Error Handling

> Rust error handling conventions for Sakura Code. Based on [`docs/00-overview.md §10`](../../../docs/00-overview.md) ("DO-禁 `unwrap`、禁 `panic!`").

---

## Overview

Two-tier error strategy:

| Layer | Crate | Error type | When |
|-------|-------|-----------|------|
| **Library** | every `sakura-*` crate (except `sakura-cli`) | `thiserror::Error`-derived enum | Structured, callers pattern-match |
| **Application** | `sakura-cli` | `anyhow::Result` | Top-level where we just surface to user |

The `main()` fn in `sakura-cli` returns `anyhow::Result<()>`. Everything it calls returns a crate-specific `thiserror` enum. `?` converts library errors into `anyhow::Error` at the top level via `From` impls (thiserror → anyhow is automatic).

**Hard rules** ([`docs/00-overview.md §10`](../../../docs/00-overview.md)):
- **No `unwrap()`** except where a comment proves it cannot fail.
- **No `panic!()`** outside test code and truly unreachable branches.
- **No `expect()`** with generic messages like `"should work"`. If you expect, explain the invariant.

CI blocks PRs that regress on this via a `clippy` deny list.

---

## Per-Crate Pattern

Each crate defines ONE public error enum in `src/error.rs`:

```rust
// crates/sakura-task/src/error.rs
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TaskError {
    #[error("task directory not found: {0}")]
    NotFound(PathBuf),

    #[error("concurrent update failed after {attempts} retries")]
    ConcurrencyRetry { attempts: u32 },

    #[error("task.json at {path} failed to parse")]
    ParseFailed {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("io error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("unauthorized phase mutation — caller did not supply PhaseStateOwner")]
    UnauthorizedPhaseMutation,
}
```

Key traits used:
- `#[error("...")]` — Display format string. Include identifying info (paths, IDs).
- `#[source]` — attaches the underlying error to the error chain.
- `#[from]` — optional, generates `From<InnerError>` impl. Use sparingly — explicit context via a `.map_err()` closure is usually clearer.

---

## Propagation Rules

### Use `?` for the happy path

```rust
pub async fn load_task(path: &Path) -> Result<Task, TaskError> {
    let bytes = tokio::fs::read(path).await.map_err(|e| TaskError::Io {
        path: path.to_owned(),
        source: e,
    })?;
    let task = serde_json::from_slice(&bytes).map_err(|e| TaskError::ParseFailed {
        path: path.to_owned(),
        source: e,
    })?;
    Ok(task)
}
```

### Add context at the boundary where you have info

Don't blanket-`#[from]` a `std::io::Error` — you lose the path. Convert with `.map_err()` at the place where you know what was being opened.

### Never swallow errors silently

```rust
// BAD
if let Err(_) = writer.flush().await { /* ignore */ }
```

```rust
// GOOD — trace AND propagate (or decide explicitly what to do)
if let Err(e) = writer.flush().await {
    tracing::error!(error = ?e, "session flush failed");
    return Err(SessionError::FlushFailed(e));
}
```

### Application-layer (CLI) uses `anyhow`

```rust
// crates/sakura-cli/src/commands/start.rs
use anyhow::{Context, Result};

pub async fn run(args: StartArgs) -> Result<()> {
    let task = load_task(&args.task_dir)
        .await
        .with_context(|| format!("loading task from {}", args.task_dir.display()))?;

    let worktree = create_worktree(&task)
        .await
        .context("creating worktree for pipeline")?;

    // ...
    Ok(())
}
```

---

## Exit Codes (CLI)

`sakura-cli` maps error categories to exit codes:

```rust
// crates/sakura-cli/src/error.rs
pub enum CliExitCode {
    Success = 0,
    GenericError = 1,
    UsageError = 2,
    PermissionDenied = 3,
    TaskNotFound = 4,
    PhaseRejected = 5,
    ContextExhausted = 6,
    VerifierDenied = 7,
}
```

`main()` pattern-matches the error chain and chooses an exit code.

---

## When `unwrap` / `expect` Is OK

**Only** when the invariant is locally provable. Include a comment.

```rust
// OK — PhaseRunner only built after PhaseEntry lookup succeeded
let entry = def.phases.get(state.current).expect("current index validated by state.advance()");
```

```rust
// OK — regex compiled once at crate init via `once_cell`, infallible on static string
static SLUG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-z0-9-]+$").unwrap());
```

**Never OK**:

```rust
// BAD — file may not exist, caller has no context
let task: Task = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
```

---

## Recoverable vs Unrecoverable

| Situation | Strategy |
|-----------|----------|
| Network 5xx | 3 retries with jitter backoff (500ms base, 2x, max 16s), then fallback provider, then error to user ([`docs/00-overview.md §5.2`](../../../docs/00-overview.md)) |
| Context exhausted | Try `collapse_drain_retry` → `reactive_compact_retry` → only THEN `ContextExhausted` error |
| Tool denied by permission | Return `ToolError::PermissionDenied(reason)`, user sees reason in TUI |
| `task.json` concurrent write race | Retry with `fs2` lock; after N retries, `TaskError::ConcurrencyRetry` |
| Agent crashed mid-phase | Registry marks dead, worktree preserved, user can `sakura resume <id>` |
| Ralph Loop max iterations | `HookOutcome::VerifierDeny` → `PhaseObservation::RalphMaxReached` → alert user, don't auto-proceed |

---

## Logging Errors

Every error that is propagated also gets logged at the boundary where it occurred. See [`logging-guidelines.md`](./logging-guidelines.md). Don't log the same error at every `?` — log once at the decision point.

```rust
// Bad — error logged at every layer, noisy
fn layer_a() -> Result<_> {
    layer_b().map_err(|e| { tracing::error!(?e); e })?
}
fn layer_b() -> Result<_> {
    layer_c().map_err(|e| { tracing::error!(?e); e })?  // redundant
}
```

```rust
// Good — propagate through `?`, log at the boundary that decides what to do
fn top_level() -> Result<_> {
    match layer_a() {
        Ok(v) => Ok(v),
        Err(e) => {
            tracing::error!(error = ?e, "pipeline failed at top level");
            Err(e)
        }
    }
}
```

---

## `anyhow` vs `thiserror` Decision Matrix

| You want to... | Use |
|---------------|-----|
| Let callers pattern-match on error variants | `thiserror` |
| Signal structured failure across a trait boundary | `thiserror` |
| Return from `main()` / `cli` command handler | `anyhow::Result` |
| Add a contextual wrapper message | `anyhow::Context` + `.context()` / `.with_context()` |
| Preserve error chain for debugging | either — both implement `source()` |

Never use `anyhow` inside a library crate. Library consumers can't pattern-match on it — they'd have to downcast, which leaks internal types.

---

## Anti-Patterns

### Do NOT: use `String` as an error type

```rust
// BAD
async fn load() -> Result<Task, String> { ... }
```

No chain, no pattern-matching, no context. Always define a real error type.

### Do NOT: swallow and rewrap without context

```rust
// BAD
tokio::fs::read(path).await.map_err(|_| TaskError::LoadFailed)?;
// loses: which path? which I/O error?
```

### Do NOT: `panic!` on user input

Parsing, config loading, path parsing — return `Err`, not `panic!`.

### Do NOT: use `.expect()` with a non-explanatory string

```rust
// BAD
let port = env::var("PORT").unwrap().parse().expect("failed");
```

---

## Related Docs

- [`docs/00-overview.md §10`](../../../docs/00-overview.md) — development principles including no-`unwrap`
- [`logging-guidelines.md`](./logging-guidelines.md) — when/what to log on error
- [`quality-guidelines.md`](./quality-guidelines.md) — CI enforcement
