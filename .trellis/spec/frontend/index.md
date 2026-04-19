# Frontend Development Guidelines (TUI)

> Best practices for `sakura-tui` — the terminal UI crate built on `ratatui` + `crossterm`.
>
> **Scope** — the `sakura-tui` crate only. Core Rust guidelines (agent loop, pipeline, providers, tools, storage, etc.) live under [`backend/`](../backend/index.md).
>
> **Note on naming** — Sakura is a terminal tool. "Frontend" here means **TUI**, not web. Some file names below (e.g., `hook-guidelines.md`) are retained for Trellis slash-command compatibility; see each file for its actual scope.

---

## Overview

`sakura-tui` uses an Elm-like architecture: Model (`AppState`) → Update (`Action` / `SessionEvent`) → View (panes + widgets). Mutation has exactly two entry points: `AppState::update(Action)` for user input, `AppState::ingest(SessionEvent)` for events from the agent layer. Rendering is gated by `DirtyBits` — no redraw on clean state.

Authoritative design: [`docs/10-tui.md`](../../../docs/10-tui.md).

---

## Pre-Development Checklist

Read these before touching TUI code:

| If you're working on... | Read |
|-------------------------|------|
| Any TUI file | [`directory-structure.md`](./directory-structure.md) — crate layout, panes vs widgets |
| A widget or pane | [`component-guidelines.md`](./component-guidelines.md) — widget pattern, theme, unicode-width, diff rendering |
| Event handling (keyboard / mouse / session events) | [`hook-guidelines.md`](./hook-guidelines.md) — main loop, event routing, backpressure |
| `AppState` or a mutation | [`state-management.md`](./state-management.md) — Action/SessionEvent, DirtyBits |
| Any Rust code | [`type-safety.md`](./type-safety.md) — newtype IDs, enums, `#[non_exhaustive]`, secret types |
| Rendering performance or accessibility | [`quality-guidelines.md`](./quality-guidelines.md) — 60 Hz, idle CPU < 5%, NO_COLOR, terminal safety |

For core Rust rules (clippy, fmt, errors, tracing, testing), also read [`../backend/quality-guidelines.md`](../backend/quality-guidelines.md) — TUI code follows them all.

---

## Guidelines Index

| Guide | Description | Status |
|-------|-------------|--------|
| [Directory Structure](./directory-structure.md) | `sakura-tui` crate layout: `panes/`, `widgets/`, `input/`, feature flags | Filled (Sakura-specific) |
| [Component Guidelines](./component-guidelines.md) | Widget vs pane, ratatui patterns, theme, syntect, diff, unicode-width | Filled (Sakura-specific) |
| [Hook Guidelines](./hook-guidelines.md) | **Event handling** — main loop, crossterm events, SessionEvent ingestion, backpressure (filename retained for Trellis command compat) | Filled (repurposed for TUI events) |
| [State Management](./state-management.md) | `AppState`, Action enum, SessionEvent ingestion, DirtyBits | Filled (Sakura-specific) |
| [Type Safety](./type-safety.md) | Newtype IDs, enums for closed sets, runtime invariants, secrets | Filled (Sakura-specific) |
| [Quality Guidelines](./quality-guidelines.md) | Perf budgets, accessibility, cross-platform terminal support, golden tests | Filled (Sakura-specific) |

---

## Key Architectural Rules (TUI-specific)

1. **Widgets are pure** — they take `&AppState` (or builder args), render, return. No mutation.
2. **Single mutation points** — `AppState::update(Action)` and `AppState::ingest(SessionEvent)`. Nothing else.
3. **Dirty tracking gates rendering** — `terminal.draw` runs only if `consume_dirty()` returns non-empty bits.
4. **No direct I/O in TUI** — terminal I/O (via ratatui) only. Async work lives in `sakura-agent`; results arrive as `SessionEvent`.
5. **Colors via theme only** — no hard-coded `Color::*`. Supports `NO_COLOR`, color-blind palettes.
6. **Unicode width via `unicode-width`** — never `.len()` or `.chars().count()`.
7. **Terminal mode restored on exit AND panic** — RAII guard + panic hook.

---

## Authoritative Sources

When these guidelines disagree with `docs/`, the `docs/` directory wins and this guide must be updated:

- [`docs/10-tui.md`](../../../docs/10-tui.md) — TUI architecture, panes, widgets, event model
- [`docs/00-overview.md §5.1`](../../../docs/00-overview.md) — performance budgets
- [`docs/00-overview.md §5.4`](../../../docs/00-overview.md) — accessibility
- [`docs/12-project-structure.md §4`](../../../docs/12-project-structure.md) — `sakura-tui` crate deps and features

---

**Language**: All documentation is written in **English**.
