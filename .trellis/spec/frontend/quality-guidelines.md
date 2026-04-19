# Quality Guidelines (TUI)

> Quality standards specific to `sakura-tui`: rendering performance, accessibility, cross-platform terminal compatibility. Core Rust rules in [`../backend/quality-guidelines.md`](../backend/quality-guidelines.md) apply here too.

---

## Overview

TUI quality has three dimensions beyond general code quality:

1. **Rendering performance** — 60 Hz budget, idle CPU < 5%, dirty-bit-gated draws.
2. **Accessibility** — color-blind safe palettes, `NO_COLOR` support, screen-reader-friendly diff markers.
3. **Cross-platform** — Windows Terminal, conhost, macOS Terminal, iTerm2, Linux common emulators.

---

## Performance Budgets (from [`docs/00-overview.md §5.1`](../../../docs/00-overview.md))

| Metric | Budget | Enforcement |
|--------|--------|-------------|
| Cold start to REPL prompt | ≤ 200 ms | `cargo xtask bench cold_start` |
| Hot start | ≤ 50 ms | `cargo xtask bench hot_start` |
| Stream rendering throughput | ≥ 400 tokens/s | UI does not apply backpressure to provider |
| Idle REPL CPU | < 5% | manual + CI on M3 reference |
| Idle REPL RSS | ≤ 60 MB | same |
| Ctrl-C to clean exit | ≤ 500 ms | integration test |
| Frame render (no dirt) | 0 redraws | dirty tracking enforced |
| Frame render (full redraw) | < 16 ms | criterion bench `render_frame` |

CI runs a criterion bench over the full frame render at the 99th percentile terminal size (200×60). Regressions > 10% fail CI.

---

## Dirty Tracking — Required

No widget redraws a clean region. See [`state-management.md#dirty-tracking`](./state-management.md).

```rust
_ = tick.tick() => {
    let dirty = state.consume_dirty();
    if dirty.is_empty() {
        continue;       // no render
    }
    terminal.draw(|f| render_all(f, &state, dirty))?;
}
```

**Test** — `tests/dirty_tracking.rs` asserts that each mutation in `AppState::update` and `AppState::ingest` sets at least one dirty bit. Adding a mutation without a dirty marker is a bug.

---

## Accessibility (from [`docs/00-overview.md §5.4`](../../../docs/00-overview.md))

### Color-blind Friendly Default Palette

Default `Theme` uses colors distinguishable under deuteranopia/protanopia/tritanopia. Acceptable palettes:

- Okabe-Ito 8-color set
- Wong colorblind-safe palette

Never rely on red-vs-green alone to convey meaning. Use symbol + color together:

```rust
// GOOD — error marker visible regardless of color perception
Line::from(vec![
    Span::styled("✗ ", theme.error_symbol),     // glyph carries meaning
    Span::styled("failed", theme.error_text),
])

// BAD — only red color distinguishes
Span::styled("failed", theme.error_text)
```

### `NO_COLOR` Environment Variable

If `NO_COLOR=1` is set, load the `MonochromeTheme` at startup. All styles drop to white-on-default. Every widget that sets a style must route through `theme.*` so this works automatically.

```rust
// crates/sakura-tui/src/theme.rs
pub fn load_theme(cfg: &Config) -> Theme {
    if std::env::var_os("NO_COLOR").is_some() {
        return Theme::monochrome();
    }
    cfg.theme.clone()
}
```

### `--no-color` CLI Flag

Same effect as `NO_COLOR` env var. Flag wins if both are set.

### Diff Markers

Every inline diff line uses text markers in addition to color:

```text
{+ added line +}
{- removed line -}
```

This makes diffs readable under `NO_COLOR` AND by screen readers. Never use color alone.

### No Uninvited Animation

- Spinner is configurable OFF: `ui.spinner = "off"` in `config.toml`.
- No blinking text, ever.
- No auto-scroll in transcript — user drives scroll.

### Screen Reader Labels

Alt-text / ARIA equivalents in terminal are scarce, but include:

- Tab/pane labels as text in frames (`Transcript`, `Input`, `Pipeline`).
- Status bar as a single line with clear prefixes (`model: claude-opus-4-7  cost: $0.12`).
- Don't rely on spatial layout alone for semantics.

---

## Cross-Platform Terminal Support

### Windows

- **Windows Terminal** — first-class target. Test with true-color rendering.
- **conhost (legacy)** — second-class but must not crash. Unicode width is flaky; test CJK + emoji.
- **PowerShell vs cmd** — both must launch and exit cleanly.

Known caveats:
- bracketed paste may be unreliable on older conhost; detect support via `crossterm`.
- truecolor only when `COLORTERM=truecolor` or on modern Windows Terminal.

### macOS

- **Terminal.app** — first-class. Default profile supports 256 colors; truecolor needs explicit enable.
- **iTerm2** — first-class. Supports everything.

### Linux

- **gnome-terminal, xterm, konsole, alacritty, kitty** — first-class.
- **tmux / screen** — test that keybindings + resize propagate correctly.

### Remote SSH + Terminal Multiplexer

- Under tmux, bracketed-paste, mouse events, and truecolor depend on tmux config.
- Set up with `term = "xterm-256color"` in tmux.conf recommended; document this.

---

## Unicode Width — Always Use `unicode-width`

```rust
use unicode_width::UnicodeWidthStr;

// CORRECT — visible width including CJK / emoji / combining chars
let cols = text.width();

// WRONG — byte count
let cols = text.len();

// WRONG — char count (breaks for CJK: 日本 is 2 chars but 4 cols)
let cols = text.chars().count();
```

Never `.truncate(n)` a string by byte count if it may contain multi-byte chars.

---

## Testing

### Golden Tests via `insta`

Snapshot full-frame renders for representative states:

```rust
#[test]
fn transcript_with_user_and_assistant_renders() {
    let state = AppState::test_fixture_with_two_messages();
    let buffer = render_to_buffer(&state, (80, 24));
    insta::assert_snapshot!(buffer_to_string(&buffer));
}
```

Snapshots live in `tests/snapshots/` and are reviewed like diffs. A snapshot change without a UI change is a bug.

### Keymap Tests

Every keymap entry has a test:

```rust
#[test]
fn ctrl_c_maps_to_cancel() {
    let state = AppState::default();
    let ev = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(keymap::map_event(&ev, &state), Some(Action::Cancel));
}
```

### Dirty-Bit Tests

Every mutation in `update` and `ingest` asserts the expected bits:

```rust
#[test]
fn append_text_delta_dirties_transcript() {
    let mut state = AppState::default();
    state.ingest(SessionEvent::TextDelta { turn_id: TurnId(1), delta: "hi".into() });
    let d = state.consume_dirty();
    assert!(d.contains(DirtyBits::TRANSCRIPT));
}
```

### Performance Benches

`benches/render_frame.rs` uses `criterion` to measure full-frame render cost. Baseline recorded; regression > 10% fails.

---

## Terminal Mode Safety

The TUI enters alternate screen + raw mode on startup and MUST restore on exit — even on panic:

```rust
// crates/sakura-tui/src/app.rs
pub fn run(...) -> Result<(), TuiError> {
    let _guard = TerminalGuard::enter()?;    // RAII: drops restore
    // ... main loop ...
    Ok(())
}

struct TerminalGuard;
impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        crossterm::execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
        Ok(Self)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(io::stdout(), DisableBracketedPaste, DisableMouseCapture, LeaveAlternateScreen);
        let _ = crossterm::terminal::disable_raw_mode();
    }
}
```

**Panic hook** — also restore terminal state, otherwise a panic leaves the user with a scrambled terminal:

```rust
let orig = std::panic::take_hook();
std::panic::set_hook(Box::new(move |info| {
    let _ = crossterm::terminal::disable_raw_mode();
    let _ = crossterm::execute!(io::stdout(), LeaveAlternateScreen);
    orig(info);
}));
```

---

## Forbidden Patterns

### Do NOT: `println!` / `eprintln!` in TUI code

Ratatui owns stdout while in alt-screen mode. A stray print corrupts the display. Use `tracing` (writes to log file, not terminal).

### Do NOT: hard-code colors

All colors via `state.theme.*`. Hard-coded colors break `NO_COLOR` and alternate palettes.

### Do NOT: measure string width with `.len()` or `.chars().count()`

Use `unicode_width::UnicodeWidthStr::width`. See above.

### Do NOT: redraw on every event

Dirty tracking exists for a reason. Idle CPU must stay < 5%.

### Do NOT: block `terminal.draw`

Render is synchronous and budgeted. Async work goes to `JoinSet` in `AppState::pending_tasks`.

### Do NOT: depend on terminal features without fallback

Mouse events, bracketed paste, truecolor — detect availability, fall back gracefully.

### Do NOT: use blinking text, rapid animation, or auto-scroll

Accessibility violation. Spinner must be configurable off.

### Do NOT: leave terminal in raw mode on exit/panic

Always restore via RAII guard + panic hook.

### Do NOT: ship without golden tests for major pane states

Regression in rendering is silent without snapshot tests.

---

## Code Review Checklist (TUI-specific)

- [ ] All colors come from `state.theme.*`, no hard-coded `Color::*`
- [ ] Every mutation sets at least one `DirtyBits`
- [ ] `terminal.draw` is called only when `consume_dirty()` is non-empty
- [ ] String width uses `unicode-width`, not `.len()`
- [ ] Widget `render` is pure; no state mutation
- [ ] Panes take `&AppState` (immutable); no mutation
- [ ] Keymap entries have unit tests
- [ ] New panes have golden snapshot tests
- [ ] Bracketed paste / mouse / true-color are feature-detected
- [ ] `NO_COLOR` env var honored via `Theme::monochrome`
- [ ] Diff/error use symbol + color, not color alone
- [ ] Terminal mode restored on exit AND panic

---

## Related Docs

- [`docs/10-tui.md`](../../../docs/10-tui.md) — full TUI design
- [`docs/00-overview.md §5.1`](../../../docs/00-overview.md) — performance budgets
- [`docs/00-overview.md §5.4`](../../../docs/00-overview.md) — accessibility
- [`../backend/quality-guidelines.md`](../backend/quality-guidelines.md) — core Rust quality rules
- [`state-management.md`](./state-management.md) — AppState + dirty tracking
- [`component-guidelines.md`](./component-guidelines.md) — widget patterns
- [`type-safety.md`](./type-safety.md) — type patterns
