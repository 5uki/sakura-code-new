# Event Handling Guidelines (TUI)

> How the `sakura-tui` crate handles terminal input events (`crossterm`) and async session events (from `sakura-agent` / `sakura-sdk`).
>
> **Note on filename** — this file is named `hook-guidelines.md` for Trellis slash-command compatibility. "Hook" in Sakura's Rust backend refers to the `RustHook` trait (see [`../backend/directory-structure.md`](../backend/directory-structure.md) and [`docs/09-plugins-skills.md`](../../../docs/09-plugins-skills.md)) — that is NOT a TUI concept. This doc covers **TUI event handling**, which is the closest frontend analogue.
>
> Authoritative design: [`docs/10-tui.md §11`](../../../docs/10-tui.md).

---

## Overview

The TUI has **two** event sources, merged by the main loop:

1. **Terminal input events** — keyboard / mouse / resize, polled via `crossterm::event::poll`.
2. **Session events** — messages, token deltas, pipeline progress, registry changes. Received via `mpsc::Receiver<SessionEvent>` from the agent/pipeline.

Both funnel into `AppState::update(Action)` — the single mutation point. No widget mutates state directly.

---

## Main Loop Skeleton

```rust
// crates/sakura-tui/src/app.rs
pub async fn run(
    mut terminal: Terminal<impl Backend>,
    mut session_rx: mpsc::Receiver<SessionEvent>,
    action_tx: mpsc::Sender<UserAction>,        // outbound to sakura-agent
    cancel: CancellationToken,
) -> Result<(), TuiError> {
    let mut state = AppState::new();
    let mut tick = tokio::time::interval(Duration::from_millis(16));  // 60 Hz cap

    loop {
        tokio::select! {
            biased;

            _ = cancel.cancelled() => break,

            // Terminal input
            _ = tokio::task::yield_now(), if crossterm::event::poll(Duration::ZERO)? => {
                let ev = crossterm::event::read()?;
                if let Some(action) = keymap::map_event(&ev, &state) {
                    state.update(action, &action_tx);
                }
            }

            // Async session events
            Some(ev) = session_rx.recv() => {
                state.ingest(ev);
            }

            // Redraw on tick IF dirty
            _ = tick.tick() => {
                if state.consume_dirty().any() {
                    terminal.draw(|f| render::render_all(f, &state))?;
                }
            }
        }
    }

    Ok(())
}
```

Key properties:

- **`biased` `select!`** — handle cancellation first, input next, session events, then tick. Prevents starvation.
- **`tokio::time::interval(16ms)`** — cap at ~60 Hz. Render only runs if `consume_dirty()` reports dirt.
- **Crossterm poll(ZERO)** — non-blocking check; `read()` is cheap once an event is known to exist.
- **Single mutation point** — `state.update()` or `state.ingest()`. Neither is called from anywhere else.

---

## Terminal Input → Action

Keyboard mapping lives in `src/input/keymap.rs`. `crossterm::event::Event` is mapped to an `Action` enum:

```rust
// crates/sakura-tui/src/input/keymap.rs
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

pub fn map_event(ev: &Event, state: &AppState) -> Option<Action> {
    match ev {
        Event::Key(key) => map_key(key, state),
        Event::Mouse(m) => map_mouse(m, state),
        Event::Resize(cols, rows) => Some(Action::Resize { cols: *cols, rows: *rows }),
        Event::Paste(s) => Some(Action::Paste(s.clone())),
        _ => None,
    }
}

fn map_key(key: &KeyEvent, state: &AppState) -> Option<Action> {
    use KeyCode::*;
    use KeyModifiers as Mod;

    match (key.code, key.modifiers) {
        (Char('c'), Mod::CONTROL) => Some(Action::Cancel),
        (Char('d'), Mod::CONTROL) if state.input.is_empty() => Some(Action::Quit),
        (Enter, Mod::NONE) if !state.input.is_multiline() => Some(Action::Submit),
        (Enter, Mod::SHIFT) => Some(Action::InputNewline),
        (Up, Mod::NONE) => Some(Action::ScrollUp(1)),
        (Down, Mod::NONE) => Some(Action::ScrollDown(1)),
        (PageUp, _) => Some(Action::ScrollUp(10)),
        (PageDown, _) => Some(Action::ScrollDown(10)),
        (Char(c), Mod::NONE | Mod::SHIFT) => Some(Action::InputChar(c)),
        (Backspace, _) => Some(Action::InputBackspace),
        _ => None,
    }
}
```

Rules:

- Keymap is a **pure function**. No I/O, no async.
- Context-aware keys (e.g., Enter submits only in single-line mode) pattern-match on `state`.
- Unknown keys return `None` — no-op. Don't log at `INFO`.

---

## Session Events → State Ingestion

Session events stream in from the agent layer:

```rust
// crates/sakura-tui/src/state.rs
impl AppState {
    pub fn ingest(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::AssistantMessageStart { turn_id } => {
                self.current_turn = Some(turn_id);
                self.mark_dirty(DirtyBits::TRANSCRIPT);
            }
            SessionEvent::TextDelta { delta, .. } => {
                self.transcript.append_delta(delta);
                self.mark_dirty(DirtyBits::TRANSCRIPT);
            }
            SessionEvent::ToolUseStart { id, name, .. } => {
                self.tools.insert(id, ToolInvocation { name, status: Running });
                self.mark_dirty(DirtyBits::TRANSCRIPT | DirtyBits::STATUS);
            }
            SessionEvent::ToolUseEnd { id, result, .. } => {
                if let Some(t) = self.tools.get_mut(&id) {
                    t.status = Completed(result);
                }
                self.mark_dirty(DirtyBits::TRANSCRIPT);
            }
            SessionEvent::PipelineUiSnapshot(snapshot) => {
                self.pipeline = Some(snapshot);
                self.mark_dirty(DirtyBits::PIPELINE_PANEL);
            }
            SessionEvent::CostUpdate(cost) => {
                self.cost = cost;
                self.mark_dirty(DirtyBits::STATUS);
            }
            SessionEvent::Error { message, .. } => {
                self.error_log.push(message);
                self.mark_dirty(DirtyBits::STATUS);
            }
            // ... other variants
        }
    }
}
```

Rules:

- `ingest` is synchronous. If work needs to happen (e.g., write to disk), that's the agent layer's job, not the TUI's.
- Every mutation MUST set the relevant `DirtyBits`. Forgetting = stale display.
- Never block inside `ingest`. The channel has bounded capacity; slow ingestion = backpressure on agent = stream stalls.

---

## Cancellation / Shutdown

User Ctrl+C generates `Action::Cancel`. The `update` function fires a `UserAction::Cancel` to the agent (via `action_tx`) **without** waiting:

```rust
impl AppState {
    pub fn update(&mut self, action: Action, tx: &mpsc::Sender<UserAction>) {
        match action {
            Action::Cancel => {
                let _ = tx.try_send(UserAction::Cancel);
                self.mark_dirty(DirtyBits::STATUS);
            }
            Action::Quit => {
                // main loop checks this flag and exits select!
                self.shutdown_requested = true;
            }
            // ...
        }
    }
}
```

The main loop's cancellation token (`cancel.cancelled()`) covers external shutdown (signals). Internal shutdown goes through `shutdown_requested`.

Ctrl+C to clean exit budget: **≤ 500 ms** ([`docs/00-overview.md §5.1`](../../../docs/00-overview.md)). If you need async cleanup, use a `JoinSet` with `abort_all` on the drop path.

---

## Bracketed Paste

Terminal paste events are multi-line and may contain control chars. Enable bracketed paste mode at startup:

```rust
use crossterm::event::EnableBracketedPaste;
crossterm::execute!(stdout, EnableBracketedPaste)?;
```

Handle `Event::Paste(s)` specifically — don't let the paste data pass through as individual `KeyEvent`s (which would trigger per-char keymap processing, slow and wrong for multi-line content).

---

## Mouse Events

Enable via:

```rust
use crossterm::event::EnableMouseCapture;
crossterm::execute!(stdout, EnableMouseCapture)?;
```

Scroll wheel maps to `Action::ScrollUp(3) / ScrollDown(3)`. Click selection is out of scope for 1.0. Terminal may eat some clicks for its own selection UI — that's expected.

---

## Resize

```rust
Event::Resize(cols, rows) => Action::Resize { cols, rows }
```

`AppState::update` on `Resize` sets all dirty bits. Ratatui's `Terminal::draw` handles the new size automatically — no manual recomputation needed beyond dirtying the whole screen.

---

## Async Operation Handles (spawned tasks)

If a handler needs to kick off async work (e.g., fetch a session from disk for the picker), spawn into a `JoinSet` and store the handle:

```rust
pub struct AppState {
    pending_tasks: JoinSet<()>,
    // ...
}

fn update(&mut self, action: Action) {
    match action {
        Action::LoadSessionList => {
            let tx = self.ingest_tx.clone();
            self.pending_tasks.spawn(async move {
                if let Ok(sessions) = list_sessions().await {
                    let _ = tx.send(SessionEvent::SessionListLoaded(sessions)).await;
                }
            });
        }
        _ => {}
    }
}
```

Results come back through the same `SessionEvent` channel (or a separate `InternalEvent` channel if you want to keep them off the main session stream). The `JoinSet` is dropped at shutdown, aborting all pending tasks.

---

## Backpressure

The `session_rx` mpsc has **bounded capacity** (typically 128 events). If the TUI can't keep up, the agent layer blocks on its send — intentional. This is what prevents the agent from racing far ahead of rendering.

Do NOT use `unbounded_channel` for session events. Memory explodes and debugging becomes impossible.

---

## Anti-Patterns

### Do NOT: use synchronous `crossterm::event::read()` without `poll`

```rust
// BAD — blocks the whole thread
let ev = crossterm::event::read()?;
```

Always `poll(Duration::ZERO)` first in the `select!` branch.

### Do NOT: mutate state outside `update` / `ingest`

```rust
// BAD
state.transcript.push(msg);  // directly from main loop
```

State mutation has exactly two entry points: `update(Action)` and `ingest(SessionEvent)`.

### Do NOT: issue network calls from the TUI

The TUI is I/O-free except for terminal I/O. Async work lives in `sakura-agent`. Results come back as `SessionEvent`.

### Do NOT: log at `INFO` from `ingest`

Called up to thousands of times/sec for token deltas. Use `trace!` only.

### Do NOT: forget to set dirty bits after a mutation

```rust
// BAD — state changed but screen won't reflect it
self.input.push_char(c);
// missing: self.mark_dirty(DirtyBits::INPUT);
```

### Do NOT: use `unbounded_channel` for session events

Bounded capacity is the backpressure mechanism. Losing it = memory leak.

### Do NOT: spawn unbounded tasks from event handlers

Always into a `JoinSet` owned by `AppState`. No orphan `tokio::spawn`.

---

## Related Docs

- [`docs/10-tui.md §11`](../../../docs/10-tui.md) — main loop, event sources, dirty tracking
- [`docs/00-overview.md §5.1`](../../../docs/00-overview.md) — performance + Ctrl+C budget
- [`state-management.md`](./state-management.md) — AppState shape, Action types, DirtyBits
- [`component-guidelines.md`](./component-guidelines.md) — widget patterns (read-only render)
- [`../backend/logging-guidelines.md`](../backend/logging-guidelines.md) — tracing at right level
- [`crossterm` docs](https://docs.rs/crossterm/)
