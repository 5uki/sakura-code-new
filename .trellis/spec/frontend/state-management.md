# State Management (TUI)

> `AppState` design, Action/Event handling, and dirty tracking for `sakura-tui`. Based on [`docs/10-tui.md §11`](../../../docs/10-tui.md).

---

## Overview

Sakura's TUI uses an **Elm-like architecture** (Model-Update-View):

- **Model** — `AppState` struct holds all TUI state.
- **Update** — `AppState::update(Action)` (from user input) and `AppState::ingest(SessionEvent)` (from agent/pipeline) are the only mutation points.
- **View** — panes and widgets render a read-only view of `AppState`.

State flows **one way**:

```
User keypress → Action → AppState::update   ┐
                                            ├→ State → View
Session event → AppState::ingest            ┘
```

Rendering is gated by `DirtyBits`; unchanged state skips `terminal.draw`.

---

## `AppState` Shape

```rust
// crates/sakura-tui/src/state.rs
pub struct AppState {
    // Rendered content
    pub transcript: Transcript,            // scrollback buffer
    pub input: InputBuffer,                // current prompt editor
    pub status: StatusBar,                 // model, cost, connection state
    pub tools: IndexMap<ToolUseId, ToolInvocation>,  // in-flight + recent tools

    // Pipeline state (optional, feature = "pipeline-panel")
    #[cfg(feature = "pipeline-panel")]
    pub pipeline: Option<PipelineUiSnapshot>,
    #[cfg(feature = "pipeline-panel")]
    pub registry: Option<RegistryUiSnapshot>,

    // UI state
    pub theme: Theme,
    pub focus: Focus,                      // which pane has keyboard focus
    pub layout_hint: LayoutHint,           // cached terminal size

    // Transient
    pub error_log: VecDeque<ErrorEntry>,   // bounded; newest last
    pub permission_prompt: Option<PromptDialog>,
    pub shutdown_requested: bool,

    // Coordination
    pub pending_tasks: JoinSet<()>,        // async work spawned by handlers

    // Dirty tracking
    dirty: DirtyBits,
}
```

Notes:

- **Indexed collections use `indexmap::IndexMap`** — preserves insertion order AND gives O(1) lookup.
- **`VecDeque` for bounded logs** — error log capped at e.g., 100 entries.
- **Per-pane substate** owned by the substate's type (`Transcript`, `InputBuffer`). `AppState` is the root aggregator.

---

## `Action` Enum — User-Driven State Transitions

```rust
// crates/sakura-tui/src/state.rs
pub enum Action {
    // Input
    InputChar(char),
    InputBackspace,
    InputDelete,
    InputNewline,
    Paste(String),

    // Navigation
    ScrollUp(u16),
    ScrollDown(u16),
    FocusNext,
    FocusPrev,

    // Submission
    Submit,
    Cancel,                // Ctrl+C
    Quit,                  // Ctrl+D on empty input

    // Dialogs
    AnswerPrompt(PromptAnswer),
    DismissError,

    // Layout
    Resize { cols: u16, rows: u16 },

    // Theme / config
    ToggleSpinner,
    SelectTheme(String),
}
```

Rules for adding a variant:

1. **Verb-first naming** (`Submit`, `ScrollUp`), not noun-first.
2. **Payload is minimal** — just what `update` needs. No borrowed references.
3. **No async** in `Action` handling. If async work is needed, `update` spawns into `pending_tasks`.

---

## `SessionEvent` — External State Updates

Comes from `sakura-sdk` / `sakura-agent` / `sakura-pipeline`. Variants include:

```rust
// In sakura-proto::event
pub enum SessionEvent {
    AssistantMessageStart { turn_id: TurnId },
    TextDelta { turn_id: TurnId, delta: String },
    AssistantMessageEnd { turn_id: TurnId, usage: Usage },
    ToolUseStart { id: ToolUseId, name: String, args_hash: Sha256 },
    ToolUseProgress { id: ToolUseId, chunk: ToolProgress },
    ToolUseEnd { id: ToolUseId, result: ToolResult },
    PermissionPrompt { request: PermissionRequest },
    CostUpdate(CostSnapshot),
    Error { turn_id: Option<TurnId>, message: String },
    PipelineUiSnapshot(PipelineUiSnapshot),     // feature-gated consumer
    RegistryUiSnapshot(RegistryUiSnapshot),     // feature-gated consumer
    CompactBoundary { at_idx: MessageIdx },
    SessionEnd,
    // ...
}
```

The TUI's `ingest` pattern-matches exhaustively. Adding a new variant forces all TUI code to consider it (Rust's exhaustive match is the enforcement).

---

## Dirty Tracking

```rust
bitflags! {
    pub struct DirtyBits: u32 {
        const TRANSCRIPT     = 0b00000001;
        const INPUT          = 0b00000010;
        const STATUS         = 0b00000100;
        const PIPELINE_PANEL = 0b00001000;
        const TASK_BOARD     = 0b00010000;
        const DIALOG         = 0b00100000;
        const ALL            = 0xFFFFFFFF;
    }
}

impl AppState {
    pub fn mark_dirty(&mut self, bits: DirtyBits) {
        self.dirty |= bits;
    }

    pub fn consume_dirty(&mut self) -> DirtyBits {
        let d = self.dirty;
        self.dirty = DirtyBits::empty();
        d
    }
}
```

Usage in main loop:

```rust
_ = tick.tick() => {
    let dirty = state.consume_dirty();
    if !dirty.is_empty() {
        terminal.draw(|f| {
            if dirty.contains(DirtyBits::TRANSCRIPT) { render_transcript(f, &state); }
            if dirty.contains(DirtyBits::INPUT)      { render_input(f, &state); }
            if dirty.contains(DirtyBits::STATUS)     { render_status(f, &state); }
            // ...
        })?;
    }
}
```

### Optimization — partial re-renders

For now (1.0), `terminal.draw` re-renders the whole frame even if only one pane is dirty. Ratatui's diff algorithm against the previous buffer minimizes actual terminal output. Future optimization: skip widget builds for clean panes (1.1+).

### Idle CPU target — < 5%

With dirty tracking and 60 Hz tick, idle REPL should sit near 0% CPU (tick fires, `consume_dirty` returns empty, no render, no output).

---

## Local vs Cross-Pane State

| State | Scope | Example |
|-------|-------|---------|
| Input buffer cursor position | `InputBuffer` (local to input pane) | `cursor: usize` |
| Scroll offset for transcript | `Transcript` (local to transcript pane) | `scroll_offset: usize` |
| Current turn ID | `AppState` (cross-pane: transcript + status both need it) | `current_turn: Option<TurnId>` |
| Cost snapshot | `AppState` (used by status pane) | `cost: CostSnapshot` |
| Theme | `AppState` (used by all panes) | `theme: Theme` |

Rule of thumb: if exactly one pane reads the state, keep it in that pane's substruct. If two or more panes read it, promote to `AppState`.

---

## Server / Agent State (Cached)

The TUI caches `PipelineUiSnapshot`, `RegistryUiSnapshot`, and `CostSnapshot` from the agent layer. Rules:

- **Cache is a read-through mirror** — never written by the TUI, only replaced on `ingest`.
- **Stale = OK for a frame** — if a new snapshot arrives mid-frame, next tick renders it.
- **No manual invalidation** — the agent is the source of truth; TUI trusts the latest snapshot.

---

## Derived State

For expensive-to-compute view data, cache and invalidate on the write side:

```rust
pub struct Transcript {
    messages: Vec<Message>,
    // Cache: wrapped line count for current width
    wrapped_cache: Option<(u16, usize)>,    // (width, line_count)
}

impl Transcript {
    pub fn append_delta(&mut self, delta: String) {
        // ... push delta ...
        self.wrapped_cache = None;          // invalidate
    }

    pub fn wrapped_line_count(&mut self, width: u16) -> usize {
        if let Some((cached_w, lines)) = self.wrapped_cache {
            if cached_w == width { return lines; }
        }
        let lines = compute_wrap(&self.messages, width);
        self.wrapped_cache = Some((width, lines));
        lines
    }
}
```

**Guideline** — only cache if profiling shows the recomputation is hot. Otherwise, recompute every frame; dirty tracking usually makes this irrelevant.

---

## When Global State is Justified

Promote to `AppState` directly if:

1. ≥ 2 panes read it.
2. Events from outside the TUI need to mutate it (`SessionEvent` → `ingest`).
3. User actions across panes mutate it.

Do NOT promote:
- Pane-local UI state (cursor, scroll).
- Temporary UI transitions (e.g., animation frame counters).

---

## Anti-Patterns

### Do NOT: let a widget hold `&mut AppState`

```rust
// BAD
impl Widget for TranscriptPane {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.state.scroll_offset += 1;  // ← widgets are READ-ONLY
    }
}
```

Mutation goes through `Action` → `update`. Widgets take `&AppState`.

### Do NOT: use `Arc<RwLock<AppState>>`

The TUI is single-threaded (the main loop). Session events arrive via mpsc; they're processed serially in `ingest`. No need for interior mutability.

### Do NOT: block in `update` or `ingest`

No `.await` on long-running I/O. Spawn into `pending_tasks`; result flows back as a `SessionEvent`.

### Do NOT: forget `mark_dirty` after mutation

Display goes stale. Write tests that assert dirty bits are set for every relevant mutation.

### Do NOT: use unbounded channels for session events

See [`hook-guidelines.md`](./hook-guidelines.md) — bounded channels provide backpressure.

### Do NOT: expose `AppState` outside the `sakura-tui` crate

`AppState` is TUI-internal. The boundary is `SessionEvent` inbound and `UserAction` outbound. Never make `AppState` fields `pub(crate)` leak to other crates.

### Do NOT: cache derived state forever without invalidation

Always invalidate on write. A cache that isn't invalidated is a source of "why doesn't it update?" bugs.

---

## Related Docs

- [`docs/10-tui.md §11`](../../../docs/10-tui.md) — state shape, event model, dirty tracking
- [`hook-guidelines.md`](./hook-guidelines.md) — main loop, event routing
- [`component-guidelines.md`](./component-guidelines.md) — widget conventions (read-only)
- [`type-safety.md`](./type-safety.md) — type patterns (newtype IDs, enums)
- [`quality-guidelines.md`](./quality-guidelines.md) — performance budgets (idle CPU, render latency)
