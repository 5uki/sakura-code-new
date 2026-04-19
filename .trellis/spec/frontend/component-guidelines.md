# Widget & Pane Guidelines

> Conventions for building reusable TUI widgets and top-level panes in `sakura-tui` using [`ratatui`](https://ratatui.rs/). Authoritative design: [`docs/10-tui.md`](../../../docs/10-tui.md).

---

## Overview

Sakura's TUI is structured as:

- **Panes** — top-level screen regions (Transcript, Input, Status, Pipeline, Task Board). One file per pane in `src/panes/`.
- **Widgets** — reusable `ratatui::Widget` / `StatefulWidget` implementations. Pure view, no state mutation. One file per widget in `src/widgets/`.

Both are strictly **views**. All mutation flows through `AppState::update(Action)` in the Elm-like update loop. See [`state-management.md`](./state-management.md).

---

## Widget vs Pane — which to build

| You want... | Build a... |
|-------------|-----------|
| A reusable piece (message bubble, diff block, spinner) | **Widget** in `src/widgets/` |
| A top-level screen region tied to a specific state slice | **Pane** in `src/panes/` |

Panes compose widgets. Widgets never compose panes.

---

## Widget Pattern — Stateless

For widgets that carry all their data in the struct:

```rust
// crates/sakura-tui/src/widgets/message_block.rs
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::Style,
    widgets::{Paragraph, Widget, Wrap},
};

pub struct MessageBlock<'a> {
    role: Role,
    content: &'a str,
    style: Style,
}

impl<'a> MessageBlock<'a> {
    pub fn new(role: Role, content: &'a str) -> Self {
        Self {
            role,
            content,
            style: Style::default(),
        }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }
}

impl<'a> Widget for MessageBlock<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let prefix = match self.role {
            Role::User => "you: ",
            Role::Assistant => "sakura: ",
            Role::Tool => "tool: ",
        };
        let text = format!("{}{}", prefix, self.content);
        Paragraph::new(text)
            .style(self.style)
            .wrap(Wrap { trim: true })
            .render(area, buf);
    }
}
```

Notes:
- Widget takes `self` by value in `render` — ratatui convention.
- Builder pattern for optional config (`fn style(mut self, ...)`).
- Pure function of inputs to Buffer mutation. No side effects.

---

## Widget Pattern — Stateful

For widgets that need persistent state across frames (scroll position, cursor, etc.):

```rust
// crates/sakura-tui/src/widgets/scrollable_list.rs
use ratatui::widgets::{StatefulWidget, ListState};

pub struct ScrollableList<'a> {
    items: &'a [ListItem<'a>],
    highlight_style: Style,
}

impl<'a> StatefulWidget for ScrollableList<'a> {
    type State = ListState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        // state.selected(), state.offset() available for scroll logic
        // ...
    }
}
```

The `ListState` lives in `AppState`, not in the widget. Widget reads and updates it during render; logic updates it from `Action` handlers.

---

## Pane Pattern

Each pane has a `render(frame, area, state)` function:

```rust
// crates/sakura-tui/src/panes/transcript.rs
use crate::state::AppState;
use crate::widgets::MessageBlock;

pub fn render(frame: &mut Frame, area: Rect, state: &AppState) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title("Transcript")
        .style(state.theme.transcript_border);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Compute visible message window from scroll state
    let visible = state.transcript.visible_range(inner.height);
    let layout = Layout::vertical(
        visible.iter().map(|_| Constraint::Min(1)).collect::<Vec<_>>()
    ).split(inner);

    for (msg, row) in visible.iter().zip(layout.iter()) {
        MessageBlock::new(msg.role, &msg.content)
            .style(state.theme.role_style(msg.role))
            .render(*row, frame.buffer_mut());
    }
}
```

Notes:
- Panes take `&AppState` (immutable borrow).
- They may call any number of widgets.
- No async code in `render`. No I/O. No `tokio::spawn`.
- Layout computation is pure — same inputs → same output.

---

## Props (Constructor Arguments)

Widgets should take their inputs via the constructor + builder pattern:

```rust
MessageBlock::new(role, content)
    .style(theme.user_style)
    .max_width(80)
```

**Rules**:
- Required inputs go in `new()`.
- Optional configuration goes in chained builders (`.style(...).max_width(...)`).
- Avoid long positional args — after 3, switch to builder.
- Use `&str`/`&[T]` (borrowed) over `String`/`Vec<T>` (owned) — widget rendering is a read-only pass.

---

## Composition Rules

### Panes compose widgets

```rust
// GOOD
pub fn render(frame: &mut Frame, area: Rect, state: &AppState) {
    for msg in &state.messages {
        MessageBlock::new(msg.role, &msg.content).render(...);
    }
}
```

### Widgets never compose panes

```rust
// BAD — widget spawning a pane
impl Widget for SomeWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        panes::status::render(...);  // ← wrong direction
    }
}
```

### Widgets may compose other widgets

```rust
// OK — a higher-level widget using lower-level ones
impl Widget for AssistantMessageWithDiff<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let [text_area, diff_area] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(self.diff_lines as u16),
        ]).areas(area);

        MessageBlock::new(Role::Assistant, &self.text).render(text_area, buf);
        DiffView::new(&self.diff).render(diff_area, buf);
    }
}
```

---

## Dirty Tracking

Widgets do NOT track dirty state themselves. `AppState::consume_dirty()` tells the main loop whether to redraw. If `dirty_bits == 0`, the whole frame is skipped — widget `render` is not called. See [`state-management.md`](./state-management.md).

---

## Themes

All colors come from `state.theme`, never hard-coded:

```rust
// BAD
block.style(Style::default().fg(Color::Cyan))

// GOOD
block.style(state.theme.user_message_fg)
```

`Theme` is loaded from TOML at startup via `sakura-config`. `--no-color` swaps to a monochrome `Theme` variant. See [`quality-guidelines.md`](./quality-guidelines.md#accessibility) for palette rules.

---

## Syntax Highlighting — `syntect`

Code blocks use the `syntect` crate (behind `feature = "syntect"`). Use the shared `SyntaxSet` loaded once at startup:

```rust
use crate::widgets::code_block::CodeBlock;

CodeBlock::new(source_code)
    .language("rust")
    .theme(&state.theme.syntect_theme)
    .render(area, buf);
```

`syntect` is expensive — lazy-load syntax defs on first use, not at startup. Otherwise cold-start budget (200ms) blows up.

---

## Diff Rendering — `similar`

Inline diffs use the `similar` crate:

```rust
DiffView::new(&diff)
    .added_style(state.theme.diff_add)
    .removed_style(state.theme.diff_remove)
    .context_lines(3)
    .render(area, buf);
```

Diff lines use `{+...+}` / `{-...-}` text markers alongside color, so screen readers pick up changes even without the color cue. See accessibility rules.

---

## Unicode Width

Always use `unicode-width` to measure visible width, never `.len()` or `.chars().count()`:

```rust
use unicode_width::UnicodeWidthStr;

let visible_cols = text.width();  // correct for CJK, emoji
let wrong = text.chars().count();  // broken for 全角 characters
```

`ratatui` handles this internally for its own buffers, but any time you're manually laying out text (e.g. wrapping, truncation, alignment), use `unicode-width`.

---

## Accessibility

- **Color-blind palettes** — default palette must be CB-friendly. Alternate palettes in `theme.rs`.
- **`NO_COLOR` env var** — respect it by loading the monochrome theme.
- **Screen readers** — set terminal-aware labels via [`accessibility.rs`](./directory-structure.md). Diff markers `{+...+}` / `{-...-}` are essential.
- **No unsolicited animation** — spinner configurable off via `ui.spinner = "off"` in config. No auto-scrolling, no blink.

See [`docs/00-overview.md §5.4`](../../../docs/00-overview.md).

---

## Anti-Patterns

### Do NOT: mutate state inside `render`

```rust
// BAD
impl Widget for TranscriptPane<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        self.state.offset += 1;  // ← NEVER
    }
}
```

Render is read-only. State changes go through `AppState::update(Action)`.

### Do NOT: hard-code colors

```rust
// BAD
.fg(Color::Cyan)

// GOOD
.fg(state.theme.accent)
```

### Do NOT: poll async events in `render`

Render is synchronous, non-blocking. Async event ingestion happens in the main loop's mpsc receiver, which updates `AppState` outside of render.

### Do NOT: assume terminal size

Always use `Rect` from layout. Don't read `crossterm::terminal::size()` inside widgets — ratatui already gave you the area.

### Do NOT: emit tracing events at `INFO` inside `render`

Render runs up to 60 times/sec. Spamming `INFO` floods logs. `trace!` is fine for local debugging.

### Do NOT: `println!` / `eprintln!` from TUI

Stdout/stderr are owned by ratatui while in alt-screen mode. A stray `println!` corrupts the display.

---

## Related Docs

- [`docs/10-tui.md`](../../../docs/10-tui.md) — full TUI design, pane layout, event model
- [`directory-structure.md`](./directory-structure.md) — where widgets and panes live
- [`state-management.md`](./state-management.md) — AppState shape, Action types
- [`hook-guidelines.md`](./hook-guidelines.md) — event handling (key, mouse, resize, async ingestion)
- [`type-safety.md`](./type-safety.md) — type patterns
- [`quality-guidelines.md`](./quality-guidelines.md) — accessibility, performance budgets
