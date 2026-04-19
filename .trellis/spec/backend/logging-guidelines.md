# Logging Guidelines

> Structured observability for Sakura Code using [`tracing`](https://docs.rs/tracing/). Based on [`docs/00-overview.md §2.4`](../../../docs/00-overview.md) ("可观测性不可妥协").

---

## Overview

Sakura uses the `tracing` crate family for all logging and observability:

- **`tracing::Span`** for operations that have a duration (entering/exiting scope).
- **`tracing::event!` / `info!` / `warn!` / `error!` / `debug!`** for point-in-time events.
- **`tracing_subscriber::fmt`** for human-readable output (`INFO` and above → `~/.sakura/logs/sessions/<session-id>.log`).
- **`tracing_subscriber::json`** for structured JSON output (when `SAKURA_LOG=debug`).
- **`tracing-opentelemetry`** for OTLP export (opt-in via `SAKURA_OTLP_ENDPOINT`).

**Never** use `println!` or `eprintln!` for anything other than the final CLI output written to the user. Internal observability must go through `tracing`.

---

## Log Levels — When to Use Each

| Level | When |
|-------|------|
| `error!` | Unrecoverable failure or error that was surfaced to user. Always structured with `error = ?e`. Gets a metric increment. |
| `warn!` | Recoverable but unexpected: fallback provider triggered, rate limit hit, verifier re-running, config key deprecated. |
| `info!` | Normal operation milestones: turn complete, phase advance, worktree created, session resumed. Default console filter. |
| `debug!` | Detailed flow inspection: per-tool-call parameters, per-chunk stream events, cache hits. Default OFF; enabled via `SAKURA_LOG=debug`. |
| `trace!` | Extremely verbose byte-level / token-level detail. Almost never enabled except for localized debugging. |

**Rule of thumb** — if it fires more than ~100 times per second in normal use, it's `debug!` or `trace!`, not `info!`.

---

## Structured Fields

`tracing` supports structured key-value fields. Always prefer fields over interpolation:

```rust
// BAD — unstructured, hard to grep/index
tracing::info!("provider {} returned {} tokens in {}ms", provider, tokens, latency_ms);

// GOOD — structured, machine-parseable
tracing::info!(
    provider = %provider.id,
    tokens.input = input,
    tokens.output = output,
    latency_ms = latency.as_millis(),
    "provider.chat completed"
);
```

Field naming conventions:

| Prefix | Meaning |
|--------|---------|
| `id.*` | Identifiers (`id.session`, `id.turn`, `id.task`, `id.agent`) |
| `tokens.*` | Token counts (`tokens.input`, `tokens.output`, `tokens.cached`) |
| `cost.*` | Costs (`cost.usd`, `cost.total_usd`) |
| `phase.*` | Pipeline (`phase.from`, `phase.to`, `phase.iteration`) |
| `tool.*` | Tool invocation (`tool.name`, `tool.resource_key`) |
| `provider.*` | Provider (`provider.id`, `provider.model`) |
| `error` | Error chain (always `error = ?e`) |

Use `%` for `Display`, `?` for `Debug`, bare `=` for primitives.

---

## Required Spans (from [`docs/00-overview.md §2.4`](../../../docs/00-overview.md))

Every subsystem MUST emit these spans:

| Subsystem | Span name | Key fields |
|-----------|----------|-----------|
| agent loop | `turn.run` | `id.turn`, `id.session`, `provider.model`, `tokens.input`, `tokens.output`, `latency_ms` |
| tool executor | `tool.execute` | `tool.name`, `id.invocation`, `tool.resource_key`, `latency_ms`, `outcome` |
| provider | `provider.chat` | `provider.id`, `provider.model`, `request_id`, `cache.hit`, `cache.write`, `tokens.*` |
| pipeline | `pipeline.advance` | `id.task`, `phase.from`, `phase.to`, `caller` |
| pipeline | `pipeline.phase.run` | `phase.name`, `phase.role`, `phase.iteration`, `cost.usd` |
| worktree | `worktree.create` | `worktree.branch`, `worktree.base`, `worktree.path` |
| worktree | `worktree.remove` | `worktree.path`, `worktree.keep_branch` |
| registry | `registry.add` | `id.agent`, `id.pid`, `task.dir` |
| registry | `registry.remove` | `id.agent`, `reason` |
| hook | `hook.on_pre_tool_use` | `hook.name`, `tool.name`, `decision` |
| hook | `hook.ralph_verify` | `id.task`, `phase.iteration`, `verdict` |

All default to `INFO`. Include full args at `DEBUG`.

---

## Span Patterns

### Basic span

```rust
use tracing::{info_span, Instrument};

async fn run_turn(&mut self) -> Result<TurnResult, TurnError> {
    let span = info_span!("turn.run", id.turn = %self.id, provider.model = %self.model);
    async {
        // … work happens inside the span …
        tracing::info!(
            tokens.input = result.usage.input,
            tokens.output = result.usage.output,
            latency_ms = result.latency.as_millis(),
            "turn completed"
        );
        Ok(result)
    }
    .instrument(span)
    .await
}
```

### Recording on an existing span

```rust
let span = info_span!("tool.execute", tool.name = %name, tokens.output = tracing::field::Empty);
async {
    let result = do_work().await?;
    tracing::Span::current().record("tokens.output", result.output);
    Ok(result)
}.instrument(span).await
```

### Error logging

Always `?` the error chain so both Debug (which includes source) and Display render:

```rust
match provider.chat(req).await {
    Ok(r) => Ok(r),
    Err(e) => {
        tracing::error!(
            error = ?e,
            provider.id = %provider.id,
            "provider.chat failed"
        );
        Err(e)
    }
}
```

---

## What NEVER to Log

| Data | Why | Where it lives instead |
|------|-----|-----------------------|
| API keys / tokens | Credential leak | `secrecy::SecretString`; never call `expose_secret()` in log contexts |
| Complete user prompts (except at DEBUG) | User privacy + potentially PII | Log `tokens.input` + `prompt.hash = %sha256(prompt)` |
| Complete tool results | Can contain file contents, secrets | Log `tokens.output` + `tool.output_lines = N` |
| Passwords, OAuth authorization codes | Credential leak | Never log |
| File contents from `Read` tool | User data | Log `path` + `bytes` count |
| Raw HTTP headers containing `Authorization`, `Cookie`, `Set-Cookie` | Credential leak | Strip before logging |

**Secret scanner** runs on all tool outputs before they reach models ([`docs/00-overview.md §5.3`](../../../docs/00-overview.md)). Logs MUST be subject to the same redaction if they'll be shipped off-machine.

---

## Telemetry / Metrics

Metrics go via OpenTelemetry (`tracing-opentelemetry` + `opentelemetry-otlp`). Default **OFF**. Enabled via:

```bash
export SAKURA_OTLP_ENDPOINT=https://otlp.example.com:4317
```

Metrics to emit (not exhaustive):

| Metric | Unit | Labels |
|--------|------|--------|
| `sakura.turn.duration` | ms (histogram) | `provider.id`, `provider.model`, `role` |
| `sakura.provider.error` | count | `provider.id`, `error.class` |
| `sakura.tool.execution` | ms (histogram) | `tool.name`, `outcome` |
| `sakura.phase.duration` | ms (histogram) | `phase.name`, `role` |
| `sakura.cost.usd` | counter | `provider.id`, `role` |
| `sakura.ralph.iteration` | counter | `verdict` (`allow`/`deny`/`max_reached`) |
| `sakura.permission.prompt` | counter | `decision` (`approve`/`deny`/`once`/`always`) |
| `sakura.session.flush_failed` | counter | — |

Never emit metrics containing user-data labels (like full file paths or prompts). Labels are low-cardinality.

---

## Default Subscriber Layout

```rust
// crates/sakura-cli/src/telemetry.rs
pub fn init_tracing(cfg: &LoggingConfig) -> Result<()> {
    use tracing_subscriber::{prelude::*, EnvFilter, fmt};

    let file_appender = tracing_appender::rolling::never(&cfg.log_dir, "sessions.log");
    let file_layer = fmt::layer()
        .with_writer(file_appender)
        .with_ansi(false)
        .with_filter(EnvFilter::new(cfg.file_level.clone()));  // default INFO

    let stdout_layer = fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(EnvFilter::new(
            std::env::var("SAKURA_LOG").unwrap_or_else(|_| "off".into())
        ));  // nothing to stdout unless user opts in

    tracing_subscriber::registry()
        .with(file_layer)
        .with(stdout_layer)
        .with(maybe_otlp_layer(cfg))
        .init();
    Ok(())
}
```

Key properties:

- **Nothing to stderr by default** — CLI UX stays clean. Opt in with `SAKURA_LOG=info,debug`.
- **Always write to the per-session log file** — recoverable debugging info is there.
- **Use `tracing_appender::rolling`** for rotation; don't hand-roll.

---

## Anti-Patterns

### Do NOT: use `println!` / `eprintln!` for diagnostics

```rust
// BAD
eprintln!("starting turn {}", self.id);
```

```rust
// GOOD
tracing::info!(id.turn = %self.id, "turn starting");
```

### Do NOT: interpolate into log messages

```rust
// BAD — loses structure, harder to grep
tracing::info!("provider {} gave {} tokens", name, tokens);
```

```rust
// GOOD
tracing::info!(provider.id = %name, tokens.output = tokens, "provider done");
```

### Do NOT: log secrets, even "just in debug"

`Debug` printing of a struct containing `api_key: String` will leak. Wrap in `secrecy::SecretString`:

```rust
#[derive(Debug)]
pub struct ProviderConfig {
    pub id: String,
    pub api_key: secrecy::SecretString,  // Debug prints `[REDACTED]`
}
```

### Do NOT: emit high-cardinality metric labels

```rust
// BAD — full paths blow up cardinality
metrics::counter!("tool.file_read", "path" => file_path);
```

```rust
// GOOD — hash or category
metrics::counter!("tool.file_read", "ext" => ext);
```

### Do NOT: create a new `Span` per log line

`Span` is for scopes with duration. For point events use `info!` / `warn!` etc. directly.

---

## Related Docs

- [`docs/00-overview.md §2.4`](../../../docs/00-overview.md) — observability philosophy + full span table
- [`docs/00-overview.md §5.3`](../../../docs/00-overview.md) — security: secret redaction
- [`error-handling.md`](./error-handling.md) — error logging at boundaries
- [`tracing` docs](https://docs.rs/tracing/)
