# Storage & Persistence Guidelines

> **Note** — Sakura Code is a terminal tool, not a traditional database-backed service. This doc covers **local storage**: session JSONL, SQLite FTS5 search index, Task/Registry JSON files with file locking, worktree disk strategies. No ORM, no migrations in the usual sense.
>
> The filename is kept as `database-guidelines.md` for Trellis slash-command compatibility (`/trellis:before-backend-dev`). Content is storage-oriented.

---

## Overview

Four storage subsystems, each with its own consistency / durability contract:

| Subsystem | Backend | Write path | Consistency |
|-----------|---------|-----------|-------------|
| **Session transcript** | JSONL append-only + SQLite FTS5 index (mirror) | `SessionWriter` batched flush | `FsyncPolicy` configurable |
| **Task metadata** | JSON file + `fs2` exclusive file lock | `TaskStore::update(authorized_by, closure)` | Atomic via temp-rename |
| **Agent registry** | JSON file + `fs2` shared/exclusive lock | `Registry::add/remove` | Atomic via temp-rename |
| **Worktrees** | `git worktree` checkouts, per-agent isolation | `WorktreeManager::create` | Git-native |

Rule of thumb — anything written by multiple concurrent processes/threads MUST use `fs2::FileExt` + temp-rename. Never rely on OS-level `rename` alone for JSON correctness.

---

## Crate Ownership

```
sakura-session   →  JSONL transcripts + SQLite FTS5 search
sakura-task      →  task.json (single source of truth; RepoTaskDir invariant)
sakura-registry  →  registry.json (active agent PIDs)
sakura-worktree  →  git worktree CRUD + copy strategies
```

No cross-write. `sakura-task` never writes `registry.json`; `sakura-registry` never writes `task.json`. Each crate owns its files.

---

## Session Persistence (`sakura-session`)

### Layout

```
~/.sakura/sessions/<session-id>/
├── transcript.jsonl         # append-only, canonical
├── index.sqlite             # FTS5 mirror (regeneratable from JSONL)
└── metadata.json            # session start time, model, cost
```

### Write Path

```rust
// Every assistant message or every 2s (whichever first)
writer.append(SessionEvent::AssistantMessage(msg)).await?;
// writes one line to transcript.jsonl, mirrors to SQLite FTS5

// FsyncPolicy configurable:
pub enum FsyncPolicy {
    PerMessage,            // strongest; slowest
    PerInterval(Duration), // batch (default 2s)
    PerAssistantMsg,       // default — balance
}
```

### Recovery Rule

On crash, find the last complete JSONL line (by parsing and discarding partial trailing line). Orphan `tool_use` blocks (no matching `tool_result`) get marked `cancelled` during reload. SQLite can always be rebuilt from JSONL via `sakura reindex`.

### Never do this

```rust
// BAD — silent flush failure hides crashes
if writer.flush().await.is_err() { /* ignored */ }
```

```rust
// GOOD — flush errors bubble up AND get traced
writer.flush().await.map_err(|e| {
    tracing::error!(error = ?e, session_id = %id, "session flush failed");
    SessionError::FlushFailed(e)
})?;
```

---

## Task Persistence (`sakura-task`)

### Critical Invariants

1. **`TaskSourceOfTruth::RepoTaskDir`** — `task.json` lives ONLY in the main repo under `.sakura/tasks/<slug>/`. It is **never** copied into a worktree. Worktrees use `.sakura/.current-task-ref` pointing back to the main repo path. See [`docs/00-overview.md §14.2`](../../../docs/00-overview.md).
2. **`PhaseStateOwner::PipelineEngineOnly`** — only `PipelineEngine` can mutate `task.state.current`. Every `TaskStore::update` call must pass `PhaseStateOwner::PipelineEngineOnly` as an explicit authorization parameter. Hooks/CLI cannot bypass.

### API Shape

```rust
// Every mutator requires explicit authorization:
pub trait TaskStore {
    async fn update<F>(
        &self,
        id: &TaskId,
        authorized_by: PhaseStateOwner,  // ← compile-time-enforced witness
        mutator: F,
    ) -> Result<Task, TaskError>
    where
        F: FnOnce(&mut Task) -> Result<(), TaskError> + Send;
}
```

### Write Path — Atomic Temp-Rename

```rust
// crates/sakura-task/src/store_fs.rs
async fn write_atomic(path: &Path, data: &[u8]) -> Result<(), TaskError> {
    let tmp = path.with_extension("json.tmp");
    let lock = File::create(path.with_extension("lock"))?;
    lock.try_lock_exclusive()?;                 // fs2 exclusive lock

    tokio::fs::write(&tmp, data).await?;
    tokio::fs::rename(&tmp, path).await?;       // atomic on POSIX + NTFS

    // lock released on drop
    Ok(())
}
```

### Concurrent Update Test (required)

See `tests/concurrent/task_update.rs` — 100 threads concurrently calling `TaskStore::update` must produce a final state consistent with some serial order (no lost updates).

### Never do this

```rust
// BAD — copies task.json into worktree, splits source of truth
worktree_path.join(".sakura/tasks/XX/task.json");  // double-write source
```

```rust
// BAD — bypasses PhaseStateOwner
task.state.current = 5;
fs::write("task.json", serde_json::to_vec(&task)?)?;  // raw write
```

```rust
// GOOD
store.update(&id, PhaseStateOwner::PipelineEngineOnly, |t| {
    t.state.current = 5;
    Ok(())
}).await?;
```

---

## Registry Persistence (`sakura-registry`)

### Layout

```
.sakura/workspace/<dev>/.agents/registry.json
```

### API

```rust
impl Registry {
    // exclusive lock — mutates
    pub async fn add(&self, entry: AgentEntry) -> Result<(), RegistryError>;
    pub async fn remove(&self, id: &AgentId) -> Result<(), RegistryError>;

    // shared lock — read-only
    pub async fn load(&self) -> Result<Vec<AgentEntry>, RegistryError>;

    // notify-backed watch stream
    pub fn watch(&self) -> impl Stream<Item = RegistryEvent>;
}
```

### Cross-Platform Liveness

`is_alive(pid)` detects dead agents on load:
- **Unix** — `kill(pid, 0)` → errno ESRCH means dead
- **Windows** — `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetExitCodeProcess`

Dead entries are pruned lazily on next load (no background sweep).

---

## Worktree Disk Strategy (`sakura-worktree`)

Each pipeline agent gets its own git worktree at `../sakura-worktrees/<task-slug>/`. Default location is **outside** the main repo so `grep`/`rg`/IDE searches don't double-count files.

### Copy Strategy for Large Dirs (e.g. `node_modules`)

```yaml
# .sakura/worktree.yaml
copy_dirs:
  - path: node_modules
    strategy: hardlink      # default recommended — same inodes, near-zero disk
  - path: .venv
    strategy: copy          # full copy — safer if files get mutated
```

| Strategy | Disk | Speed | Safe for in-place mutation |
|----------|------|-------|---------------------------|
| `copy` | 1x per worktree | slowest | yes |
| `hardlink` | ~0 per worktree | fast | **NO** — mutation affects all worktrees |
| `bind_mount` | 0 | instant | Linux only; requires root/user-ns |

**Default recommendation** — `hardlink` for `node_modules`, because package managers rewrite rather than mutate in place. Document this trade-off for users.

### Never do this

```rust
// BAD — unconditional full copy of node_modules (5GB × 10 worktrees = 50GB)
fs::copy_dir_all("node_modules", worktree.join("node_modules"))?;
```

---

## SQLite Usage (FTS5 only)

Sakura's only SQLite usage is the session **search index**. Rules:
- Schema is **fixed** — no user migrations. Schema version is bumped by Sakura releases; `sakura reindex` rebuilds from JSONL on version mismatch.
- **JSONL is canonical**. SQLite is a rebuildable mirror. If they disagree, JSONL wins.
- **Do not use on NFS** — SQLite WAL mode has known issues. Documented limitation.
- Use `sqlx` with `runtime-tokio` + `sqlite` features. Not `rusqlite`.

---

## Checklist — Before Adding New Storage

- [ ] Does concurrent access require `fs2` locking?
- [ ] Is the write atomic via temp-rename?
- [ ] Does crash recovery have a defined rule (which file wins)?
- [ ] Is there a runtime-invariant test for the source-of-truth?
- [ ] Are flush errors bubbled up (not swallowed) and traced?
- [ ] Is sensitive data wrapped in `secrecy::SecretString` before touching disk?

---

## Related Docs

- [`docs/08-session-memory.md`](../../../docs/08-session-memory.md) — session persistence details
- [`docs/12-project-structure.md §4`](../../../docs/12-project-structure.md) — per-crate storage layout
- [`docs/00-overview.md §14`](../../../docs/00-overview.md) — runtime invariants (TaskSourceOfTruth, PhaseStateOwner)
- [`error-handling.md`](./error-handling.md) — error propagation rules
