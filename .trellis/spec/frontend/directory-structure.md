# Directory Structure (TUI)

> **Scope** — the `sakura-tui` crate (ratatui-based terminal UI). Core Rust backend layout lives in [`.trellis/spec/backend/directory-structure.md`](../backend/directory-structure.md). Authoritative source: [`docs/10-tui.md`](../../../docs/10-tui.md) and [`docs/12-project-structure.md §6`](../../../docs/12-project-structure.md).

---

## Overview

Sakura's UI is a **terminal UI** built on [`ratatui`](https://ratatui.rs/) + [`crossterm`](https://docs.rs/crossterm/). There is no web/mobile surface. The TUI lives in a single crate `sakura-tui` with sub-modules for widgets, panes, input handling, and theming.

Dependencies (per [`docs/12-project-structure.md §3`](../../../docs/12-project-structure.md)):

```
sakura-tui
  ├──> sakura-sdk     (required — consumes SessionEvent streams)
  ├──> sakura-agent   (required — command submission, state)
  ├──> sakura-pipeline (optional; feature = "pipeline-panel")
  ├──> sakura-registry (optional; feature = "pipeline-panel")
  └──> ratatui, crossterm, syntect, similar, unicode-width
```

---

## Crate Layout

```
crates/sakura-tui/
├── Cargo.toml
├── src/
│   ├── lib.rs                 # pub use + prelude
│   ├── app.rs                 # top-level App state + main loop
│   ├── state.rs               # AppState + dirty tracking (State::consume_dirty())
│   ├── event.rs               # KeyEvent / MouseEvent / Resize routing
│   ├── theme.rs               # color palettes, loaded from TOML
│   ├── panes/                 # top-level screen regions
│   │   ├── mod.rs
│   │   ├── transcript.rs      # scrollback of messages
│   │   ├── input.rs           # multiline prompt editor
│   │   ├── status.rs          # footer: model, cost, connection
│   │   ├── pipeline.rs        # pipeline panel (feature = "pipeline-panel")
│   │   └── task_board.rs      # task picker (feature = "pipeline-panel")
│   ├── widgets/               # reusable ratatui Widget impls
│   │   ├── mod.rs
│   │   ├── message_block.rs   # one assistant or user message
│   │   ├── diff_view.rs       # inline diff rendering (similar)
│   │   ├── code_block.rs      # syntect highlighting
│   │   ├── spinner.rs         # animated spinner (disable via cfg.ui.spinner = "off")
│   │   └── prompt_dialog.rs   # permission prompts, confirm dialogs
│   ├── input/
│   │   ├── mod.rs
│   │   ├── keymap.rs          # KeyEvent → Action mapping
│   │   ├── editor.rs          # multiline text editor state
│   │   └── paste.rs           # bracketed-paste handling
│   ├── layout.rs              # compute pane rectangles from terminal size
│   ├── theme.rs               # color palettes (loaded from TOML)
│   ├── accessibility.rs       # NO_COLOR, color-blind palettes, screen-reader labels
│   └── error.rs               # TuiError (thiserror)
├── tests/
│   ├── render_golden.rs       # snapshot via insta
│   ├── keymap.rs
│   └── dirty_tracking.rs
└── benches/
    └── render_frame.rs        # frame render cost (target: 60 Hz, idle < 5% CPU)
```

---

## Module Responsibilities

| Module | Owns |
|--------|------|
| `app.rs` | Main loop: poll events → update state → render diff. Single source of render drive. |
| `state.rs` | `AppState` struct. Subscribes to `SessionEvent` via mpsc. Tracks dirty bits. |
| `panes/` | Top-level screen regions. Each pane is a self-contained view over a slice of `AppState`. |
| `widgets/` | Reusable `ratatui::Widget` / `StatefulWidget` impls. No business logic — pure view. |
| `input/` | Keyboard event → `Action`. Separate from state mutation (Elm-like update fn). |
| `layout.rs` | `fn compute_layout(terminal_size) → Layout` — pure function. |
| `theme.rs` | `Theme` struct; loaded from TOML via `sakura-config`. |
| `accessibility.rs` | Palette variants, `NO_COLOR` handling, screen-reader text markers. |

---

## Event Flow (Single Frame)

```
crossterm::event::poll()
       │
       ▼
   KeyEvent / MouseEvent / Resize
       │
       ▼
   keymap.rs → Action
       │
       ▼
   AppState::update(Action) → AppState'     (pure, synchronous)
       │
       ▼
   State::consume_dirty() → DirtyBits
       │
       ▼
   terminal.draw(|f| draw_panes(f, &state)) (only if dirty)
```

**Separately**, a background task consumes `SessionEvent` from `sakura-sdk` / `sakura-agent` and calls `AppState::ingest(event)` via mpsc. This sets dirty bits for the next render tick.

---

## Feature Flags

| Feature | Pulls in | Purpose |
|---------|----------|---------|
| `default` | `tui`, `syntect` | Minimal usable REPL |
| `syntect` | `syntect` + all syntax defs | Code block highlighting |
| `pipeline-panel` | `sakura-pipeline`, `sakura-registry` | Pipeline + task board panes |

Without `pipeline-panel`, the `panes/pipeline.rs` and `panes/task_board.rs` modules are `#[cfg(feature = "pipeline-panel")]`-gated out — no code paths exist at compile time.

---

## File Conventions

- **File size** — ≤ 500 lines per file (same as backend).
- **`src/lib.rs`** — `pub use` re-exports + prelude + crate-level doc. No logic.
- **Widgets in `widgets/`** — pure view; they MUST NOT mutate `AppState`. Mutation happens in `AppState::update`.
- **Panes in `panes/`** — one pane per file. Each pane's `render(f: &mut Frame, area: Rect, state: &AppState)` is a pure function of state.
- **Input handling in `input/`** — key → `Action` mapping, never direct state mutation.
- **Error type** — `TuiError` in `error.rs`, `thiserror`-derived.

---

## Naming Conventions

Same as backend ([`../backend/directory-structure.md`](../backend/directory-structure.md)) plus TUI-specific:

| Thing | Convention | Example |
|-------|-----------|---------|
| Widget type | `PascalCase` + `Widget` or `Pane` suffix optional | `MessageBlock`, `TranscriptPane` |
| Action enum variant | `PascalCase`, verb-first | `Action::Submit`, `Action::ScrollUp` |
| Key combo | `KeyCode` + modifier tuple in keymap.rs | `(KeyCode::Char('s'), KeyModifiers::CONTROL) → Action::Submit` |
| Theme key | `snake_case` in TOML | `[theme] user_message_fg = "cyan"` |

---

## Layout Invariant — panes are strict

The terminal is always divided into exactly these regions (constraint sizes in [`docs/10-tui.md §4`](../../../docs/10-tui.md)):

```
┌──────────────────────────────────────────────┐
│  Transcript (scrollback)                     │  ← 60% height, grows with terminal
│                                              │
│                                              │
├──────────────────────────────────────────────┤
│  Pipeline panel (optional, feature-gated)    │  ← 25% height, toggleable
├──────────────────────────────────────────────┤
│  Input (multiline editor)                    │  ← 3-8 lines, autosizes
├──────────────────────────────────────────────┤
│  Status (model, cost, connection)            │  ← 1 line
└──────────────────────────────────────────────┘
```

Terminal < 80×24 gracefully degrades: pipeline panel hidden first, then status collapses to single char, finally status disappears.

---

## Anti-Patterns

### Do NOT: mutate state inside a widget `render` method

```rust
// BAD
impl Widget for TranscriptPane<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.state.scroll_offset += 1;  // ← render is READ-ONLY
        // ...
    }
}
```

Render is a view over state. State changes go through `AppState::update(Action)`.

### Do NOT: call `terminal.draw` on every event

The main loop polls events, updates state, checks `State::consume_dirty()` — draws only if dirty. Idle CPU should be < 5%.

### Do NOT: hard-code colors in widgets

Colors come from `Theme`. Hard-coded colors break `--no-color` and color-blind palettes.

### Do NOT: subscribe to `SessionEvent` from inside a widget

Event subscription happens in `app.rs` main loop, feeds `AppState::ingest`. Widgets only see the resulting state.

### Do NOT: put TUI-only types in `sakura-proto`

`sakura-proto` is cross-crate types. A `PaneId` enum is TUI-internal and stays in `sakura-tui`.

---

## Related Docs

- [`docs/10-tui.md`](../../../docs/10-tui.md) — TUI architecture, layout, event model (authoritative)
- [`docs/12-project-structure.md §6.x`](../../../docs/12-project-structure.md) — crate layout
- [`component-guidelines.md`](./component-guidelines.md) — widget patterns
- [`state-management.md`](./state-management.md) — AppState shape, dirty tracking
- [`hook-guidelines.md`](./hook-guidelines.md) — event handling (crossterm + async)
