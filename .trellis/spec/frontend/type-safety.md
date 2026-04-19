# Type Safety (TUI & Cross-Boundary)

> Rust type-system conventions for Sakura Code, applied consistently across the Rust core AND the TUI crate. Focus here is on patterns relevant to `sakura-tui` and cross-boundary types from `sakura-proto`.

---

## Overview

Sakura takes a "types hold the system together" approach ([`docs/00-overview.md §2.3`](../../../docs/00-overview.md)):

> Claude Code expresses messages as TypeScript unions with string discriminators; Sakura uses Rust enums with strongly-typed variants. This eliminates whole classes of bugs: tool-result mismatch, orphan `tool_use` blocks, microcompact breakage. If a `match SystemMessage` forgets to handle `compact_boundary`, the compiler refuses to build.

Four key patterns:

1. **Newtype for identifiers** — no `String` IDs.
2. **Enums for closed sets** — exhaustive `match` is the invariant.
3. **`#[non_exhaustive]`** for enums exposed across crate boundaries.
4. **Runtime invariant enums** — architectural rules locked at compile time.

---

## Newtype Identifiers

Every ID in the system is a newtype, NOT `String`:

```rust
// crates/sakura-proto/src/identity.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionId(pub uuid::Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TurnId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ToolUseId(pub uuid::Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskId(pub String);  // slug form, e.g. "02-03-user-auth"

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MessageIdx(pub usize);
```

Why not `String`?

- **Prevents mix-ups** — `fn foo(session: SessionId, turn: TurnId)` can't be called with arguments in the wrong order (different types).
- **Prevents arithmetic on identifiers** — `session_id + 1` doesn't compile.
- **Self-documenting** — a `TaskId` is clearly a task, not a random string.

**In the TUI**, these IDs flow from `SessionEvent` directly. Never convert to `String` except for display.

```rust
// GOOD
pub fn format_turn_header(id: TurnId) -> String {
    format!("turn #{}", id.0)
}

// BAD
pub fn format_turn_header(id: String) -> String { … }  // caller could pass session id by mistake
```

---

## Enums for Closed Sets

When a value has a fixed set of variants, use an enum. Rust's exhaustive `match` turns a "forgot case" bug into a compile error.

### Role, Phase, and AgentRole — from `sakura-proto`

```rust
// crates/sakura-proto/src/message.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
}

// crates/sakura-proto/src/phase.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Research,
    Plan,
    Implement,
    Check,
    Finish,
    CreatePr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    Plan,
    Research,
    Implement,
    Check,
    Finish,
    Debug,
    Advisor,
}
```

### Using them in the TUI

```rust
// crates/sakura-tui/src/widgets/message_block.rs
pub fn role_style(role: Role, theme: &Theme) -> Style {
    match role {
        Role::User => theme.user_style,
        Role::Assistant => theme.assistant_style,
        Role::System => theme.system_style,
        Role::Tool => theme.tool_style,
    }
}
```

Adding `Role::Developer` to `sakura-proto` forces every `match` like the one above to add the new arm. The compiler refuses to build otherwise. This is the point.

---

## `#[non_exhaustive]` for Cross-Crate Enums

For enums that might grow variants in future versions (esp. those serialized over the wire or consumed by third-party plugins):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToolProgress {
    Started,
    Streamed(u64),       // bytes so far
    Cancelled,
    Completed,
}
```

Downstream consumers are forced to handle an unknown future variant via a catch-all:

```rust
match progress {
    ToolProgress::Started => …,
    ToolProgress::Streamed(n) => …,
    ToolProgress::Cancelled => …,
    ToolProgress::Completed => …,
    _ => … ,   // required for #[non_exhaustive]
}
```

Rule of thumb — use `#[non_exhaustive]` on enums in `sakura-proto` that are likely to grow. Internal-only enums don't need it.

---

## Runtime Invariant Enums

Four enums in `sakura-proto/src/invariants.rs` encode architectural rules at the type level. From [`docs/00-overview.md §14`](../../../docs/00-overview.md):

```rust
pub enum PhaseStateOwner { PipelineEngineOnly }
pub enum TaskSourceOfTruth { RepoTaskDir }
pub enum AgentEmbedding { Standalone, PipelinePhase }
pub enum HookEffect {
    ObserveOnly,
    RewriteInvocation(ToolInvocation),
    RequestPhaseAdvance(PhaseAdvanceRequest),
    EmitObservation(PhaseObservation),
    Block(String),
}
```

These have single or few variants — the enum exists so any future change must touch every consumer. See [`../backend/quality-guidelines.md#runtime-invariants`](../backend/quality-guidelines.md) for full explanation.

The TUI consumes `HookEffect` only indirectly (via `SessionEvent::PipelineAdvanced(...)` or similar). But **TUI code must never bypass the invariant by inferring phase state from side channels**. Rely on `SessionEvent`, not on timing or guesses.

---

## Avoiding `String` as a Type

Rule: **`String` carries unstructured text**. If the value has meaning (path, identifier, URL, log level, ...), give it a type.

| Bad | Good |
|-----|------|
| `fn open(path: String)` | `fn open(path: &Path)` or `fn open(path: PathBuf)` |
| `fn set_level(level: String)` | `fn set_level(level: tracing::Level)` |
| `fn fetch(url: String)` | `fn fetch(url: url::Url)` |
| Error variant `ParseFailed(String)` | `ParseFailed { input: String, position: usize }` |
| `status: String` (`"running"`, `"done"`) | `status: TaskStatus` (enum) |

---

## Path Handling

- **Function signatures take `&Path`** — accepts anything `AsRef<Path>` resolves to.
- **Storage uses `PathBuf`** — owned.
- **Never concat paths with `format!` / `+`** — use `path.join(other)` so the separator is platform-correct.

```rust
// BAD
let logfile = format!("{}/sessions/{}.log", cfg.log_dir, id);

// GOOD
let logfile = cfg.log_dir.join("sessions").join(format!("{id}.log"));
```

- **Expand user paths via `sakura-config::paths::expand_path`** — handles `~`, `$VAR`, `${VAR}`.

---

## Secret Types

API keys, tokens, passwords — wrap in `secrecy::SecretString`:

```rust
use secrecy::{SecretString, ExposeSecret};

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub id: String,
    pub api_key: SecretString,  // Debug prints [REDACTED]
}

// At the one place you actually need the secret:
let header = format!("Bearer {}", config.api_key.expose_secret());
// Never format `api_key` itself into anything.
```

See [`../backend/error-handling.md`](../backend/error-handling.md) and [`../backend/logging-guidelines.md`](../backend/logging-guidelines.md).

---

## Builder Pattern for Widgets

TUI widgets with optional config use a builder:

```rust
// crates/sakura-tui/src/widgets/message_block.rs
pub struct MessageBlock<'a> {
    role: Role,
    content: &'a str,
    style: Style,
    max_width: Option<u16>,
}

impl<'a> MessageBlock<'a> {
    pub fn new(role: Role, content: &'a str) -> Self {
        Self { role, content, style: Style::default(), max_width: None }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn max_width(mut self, w: u16) -> Self {
        self.max_width = Some(w);
        self
    }
}

// Usage
MessageBlock::new(role, content)
    .style(theme.assistant_style)
    .max_width(80)
```

`typed-builder` is in `[workspace.dependencies]` for more complex cases.

---

## Type-Level Feature Gating

For features that change struct shape, prefer `#[cfg(feature = "...")]` field-level gates over runtime booleans:

```rust
// GOOD — field does not exist at all when feature is off
pub struct AppState {
    pub transcript: Transcript,
    pub input: InputBuffer,

    #[cfg(feature = "pipeline-panel")]
    pub pipeline: Option<PipelineUiSnapshot>,
}
```

```rust
// BAD — field always exists, consumes memory, requires runtime checks
pub struct AppState {
    pub transcript: Transcript,
    pub input: InputBuffer,
    pub pipeline: Option<PipelineUiSnapshot>,  // always None when pipeline disabled
}
```

Same for `match` arms:

```rust
match event {
    SessionEvent::TextDelta { .. } => { … }
    #[cfg(feature = "pipeline-panel")]
    SessionEvent::PipelineUiSnapshot(s) => { … }
    _ => { … }
}
```

---

## Forbidden Patterns

### Do NOT: use `String` for IDs

```rust
// BAD
pub struct Msg {
    pub session_id: String,
    pub turn_id: String,
    pub tool_use_id: String,
}
```

Newtypes (`SessionId`, `TurnId`, `ToolUseId`). See above.

### Do NOT: use booleans where enums would be clearer

```rust
// BAD — what does true mean?
fn render(state: &AppState, is_focused: bool) -> ...

// GOOD
enum Focus { Active, Inactive }
fn render(state: &AppState, focus: Focus) -> ...
```

### Do NOT: `as` cast between numeric types silently

```rust
// BAD — silent truncation
let width = terminal_width as u16;

// GOOD
let width = u16::try_from(terminal_width).unwrap_or(u16::MAX);
// or use TryFrom explicitly and handle the error case
```

### Do NOT: use `Box<dyn Any>` to dodge type design

If you find yourself reaching for `Any`, step back and design an enum. `Any` breaks exhaustiveness and hides bugs.

### Do NOT: `unwrap()` on newtype construction from wire data

```rust
// BAD
let id = SessionId(Uuid::parse_str(&raw).unwrap());

// GOOD — use TryFrom / thiserror
let id: SessionId = raw.parse().map_err(|e| ParseError::BadSessionId(e))?;
```

### Do NOT: derive `Debug` on types containing plaintext secrets

```rust
// BAD — leaks on any log line that formats this
#[derive(Debug)]
struct Creds { pub token: String }

// GOOD
#[derive(Debug)]
struct Creds { pub token: SecretString }
```

---

## Related Docs

- [`docs/00-overview.md §2.3`](../../../docs/00-overview.md) — "Types win over strings" philosophy
- [`docs/00-overview.md §14`](../../../docs/00-overview.md) — runtime invariant enums
- [`../backend/quality-guidelines.md`](../backend/quality-guidelines.md) — invariant enforcement at compile time
- [`../backend/error-handling.md`](../backend/error-handling.md) — `thiserror` enum patterns
- [`state-management.md`](./state-management.md) — AppState, Action, SessionEvent types
