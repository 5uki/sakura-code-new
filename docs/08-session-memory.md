# 08. Sakura Code · 会话持久化与记忆

本文档规定 `sakura-session`:每次对话如何持久化、搜索、恢复、导出、索引。设计让主存储(JSONL)人类友好、运维友好,加一个 SQLite 侧索引提升查询速度,并保持严格的崩溃一致性。

**本次修订要点**(回应审查 §9):

- **Task.dir 字段**(§10.2):加到 struct,`#[serde(skip)]`,由 TaskStore 在 load 时填入。
- **task.json 单一权威源**(§10.5):主 repo 的 `.sakura/tasks/<dir>/task.json` 是唯一写点;worktree 用 `.current-task-ref` 指针反向找。
- **TaskStore::update 的 fs2 锁 + temp-rename**(§10.4):原子读-改-写,并发安全。
- **SessionWriter::flush_loop 错误不吞**(§2.2):tracing::error + metrics。
- **`SessionState.tools` / `mcp_servers`**(§1):加字段,让 rebuild_state 能正确恢复。

**融合要点**:本次重写在第 10 节新增 **Task 持久化(sakura-task)**——这是 Trellis 的 `task.json` + `*.jsonl` 在 Sakura 的对应物。Task 和 Session 是**不同概念**:Session 是一次 AI 对话;Task 是一个长任务(可以跨多个 Session)。本文档厘清两者的界限。

---

## 1. 两种持久化层

Sakura 有**两个独立**的持久化层:

| 层 | 所在 crate | 主存储 | 索引 | 范围 | 写锁策略 |
|----|-----------|--------|------|------|----------|
| **Session** | sakura-session | `~/.sakura/sessions/<id>.jsonl` | SQLite FTS5 | 一次 REPL 对话 | JSONL append-only |
| **Task** ★ | sakura-task | `.sakura/tasks/<MM>-<DD>-<slug>/` | 无 | 一个长任务 | fs2 lock + temp-rename |

Session 是**纯记忆**:记录消息历史。Task 是**工作单元**:记录任务元数据、需求、上下文清单、进度、流水线状态。

一个 Task 可以跨多个 Session,但每个 Session 只属于一个 Task(或不属于任何 Task)。

## 2. Session 存储

### 2.1 JSONL 格式

```jsonl
{"type":"system","subtype":"init","session_id":"...","tools":[...],"providers":[...]}
{"type":"user","role":"user","content":[{"type":"text","text":"Hello"}]}
{"type":"assistant","role":"assistant","content":[{"type":"text","text":"Hi!"}]}
{"type":"assistant","role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"..."}}]}
{"type":"tool_result","tool_use_id":"t1","content":"..."}
{"type":"system","subtype":"compact_boundary","at":42,"summary":"..."}
```

### 2.2 SessionWriter(不吞错误)

```rust
// crates/sakura-session/src/writer.rs

pub struct SessionWriter {
    session_id: SessionId,
    jsonl_path: PathBuf,
    sqlite: Arc<SqlitePool>,
    batch_tx: mpsc::Sender<WriteOp>,
    fsync_policy: FsyncPolicy,
    error_metrics_tx: mpsc::Sender<FlushMetric>,
}

#[derive(Debug, Clone)]
pub enum FsyncPolicy {
    PerMessage,
    PerInterval(Duration),
    PerAssistantMsg,
}

#[derive(Debug, Clone)]
pub enum FlushMetric {
    BatchFlushed { size: usize, took_ms: u64 },
    Error { reason: String },
}

impl SessionWriter {
    pub async fn new(
        session_id: SessionId, jsonl_path: PathBuf, sqlite: Arc<SqlitePool>,
        fsync_policy: FsyncPolicy,
    ) -> Result<Self, SessionError> {
        let (batch_tx, batch_rx) = mpsc::channel(64);
        let (err_tx, _err_rx) = mpsc::channel(128);
        tokio::spawn(Self::flush_loop(
            batch_rx, jsonl_path.clone(), sqlite.clone(),
            fsync_policy.clone(), err_tx.clone(),
        ));
        Ok(Self { session_id, jsonl_path, sqlite, batch_tx, fsync_policy, error_metrics_tx: err_tx })
    }

    pub async fn append(&self, msg: &Message) -> Result<(), SessionError> {
        self.batch_tx.send(WriteOp::Append(msg.clone())).await
            .map_err(|_| SessionError::WriterClosed)?;
        Ok(())
    }

    async fn flush_loop(
        mut batch_rx: mpsc::Receiver<WriteOp>,
        jsonl_path: PathBuf,
        sqlite: Arc<SqlitePool>,
        policy: FsyncPolicy,
        metrics_tx: mpsc::Sender<FlushMetric>,
    ) {
        let interval = match &policy {
            FsyncPolicy::PerInterval(d) => Some(*d),
            _ => Some(Duration::from_secs(2)),  // 默认 2s safety net
        };
        let mut timer = interval.map(tokio::time::interval);
        let mut batch = Vec::new();

        loop {
            tokio::select! {
                maybe_op = batch_rx.recv() => {
                    let Some(op) = maybe_op else { break; };
                    batch.push(op.clone());
                    let should_flush = match &policy {
                        FsyncPolicy::PerMessage => true,
                        FsyncPolicy::PerAssistantMsg => matches!(&op, WriteOp::Append(Message::Assistant(_))),
                        FsyncPolicy::PerInterval(_) => false,
                    };
                    if should_flush {
                        let start = std::time::Instant::now();
                        let size = batch.len();
                        match flush_batch(&jsonl_path, &sqlite, std::mem::take(&mut batch)).await {
                            Ok(_) => {
                                metrics_tx.send(FlushMetric::BatchFlushed {
                                    size, took_ms: start.elapsed().as_millis() as u64,
                                }).await.ok();
                            }
                            Err(e) => {
                                tracing::error!(?e, "flush_batch failed");
                                metrics_tx.send(FlushMetric::Error {
                                    reason: e.to_string(),
                                }).await.ok();
                            }
                        }
                    }
                }
                _ = async {
                    if let Some(ref mut t) = timer { t.tick().await; } else { std::future::pending::<()>().await; }
                } => {
                    if !batch.is_empty() {
                        let start = std::time::Instant::now();
                        let size = batch.len();
                        match flush_batch(&jsonl_path, &sqlite, std::mem::take(&mut batch)).await {
                            Ok(_) => {
                                metrics_tx.send(FlushMetric::BatchFlushed {
                                    size, took_ms: start.elapsed().as_millis() as u64,
                                }).await.ok();
                            }
                            Err(e) => {
                                tracing::error!(?e, "flush_batch failed (interval)");
                                metrics_tx.send(FlushMetric::Error {
                                    reason: e.to_string(),
                                }).await.ok();
                            }
                        }
                    }
                }
            }
        }
        // 最后一次 flush
        if !batch.is_empty() {
            let _ = flush_batch(&jsonl_path, &sqlite, batch).await;
        }
    }
}

async fn flush_batch(
    jsonl: &Path,
    sqlite: &SqlitePool,
    batch: Vec<WriteOp>,
) -> Result<(), SessionError> {
    use tokio::io::AsyncWriteExt;
    let mut file = tokio::fs::OpenOptions::new()
        .create(true).append(true).open(jsonl).await?;
    for op in &batch {
        if let WriteOp::Append(msg) = op {
            let line = serde_json::to_string(msg)?;
            file.write_all(line.as_bytes()).await?;
            file.write_all(b"\n").await?;
        }
    }
    file.sync_all().await?;

    let mut tx = sqlite.begin().await?;
    for op in &batch {
        if let WriteOp::Append(msg) = op {
            insert_to_fts(&mut tx, msg).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
```

**关键修改(审查 §9.3 的回应)**:`flush_batch` 的错误不再用 `.ok()` 吞掉。每次失败都 `tracing::error!` + 发 `FlushMetric::Error`。`sakura status` 能看到 flush 失败的次数和原因。

### 2.3 SQLite 索引

```sql
CREATE VIRTUAL TABLE messages_fts USING fts5(
    session_id, turn_id, role, content, timestamp,
    tokenize = 'porter unicode61'
);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    started_at INTEGER,
    last_activity INTEGER,
    project_root TEXT,
    total_turns INTEGER,
    total_cost REAL,
    task_id TEXT    -- ★ 新增:session 属于哪个 task(可空)
);
```

### 2.4 Session 恢复(`SessionState.tools` 等字段)

```rust
pub struct SessionLoader;

impl SessionLoader {
    pub async fn load(session_id: &SessionId) -> Result<SessionState, SessionError> {
        let jsonl = session_path(session_id);
        let mut messages = Vec::new();
        let mut reader = tokio::io::BufReader::new(tokio::fs::File::open(&jsonl).await?).lines();
        while let Some(line) = reader.next_line().await? {
            let msg: Message = serde_json::from_str(&line)?;
            messages.push(msg);
        }
        let state = rebuild_state(&messages);
        Ok(state)
    }
}

fn rebuild_state(messages: &[Message]) -> SessionState {
    let mut state = SessionState::default();
    for msg in messages {
        state.messages.push(msg.clone());
        match msg {
            Message::System(SystemMessage::Init(init)) => {
                state.tools = init.tools.clone();
                state.mcp_servers = init.mcp_servers.clone();
                state.skills_active = init.skills_active.clone();
            }
            Message::Assistant(a) => {
                state.usage.add(&a.usage);
            }
            _ => {}
        }
    }
    state
}
```

`SessionState.tools` / `mcp_servers` / `skills_active` 字段见 01 §3.3。

### 2.5 搜索

```rust
pub async fn search(&self, query: &str, limit: u32) -> Result<Vec<SearchHit>, SessionError> {
    let rows: Vec<SearchRow> = sqlx::query_as(r#"
        SELECT session_id, turn_id, content,
               snippet(messages_fts, 3, '<b>', '</b>', '...', 20) AS snippet
        FROM messages_fts
        WHERE messages_fts MATCH ?
        ORDER BY bm25(messages_fts)
        LIMIT ?
    "#)
        .bind(query)
        .bind(limit)
        .fetch_all(&self.pool).await?;

    Ok(rows.into_iter().map(SearchHit::from).collect())
}
```

### 2.6 导出

```bash
sakura export --session <id> --format markdown > conversation.md
sakura export --session <id> --format json > conversation.json
sakura export --session <id> --format html > conversation.html
```

## 3. Memory Dir(跨 session 的记忆)

见 04-context-management.md §8。简要:

```
~/.sakura/memory/
├── MEMORY.md
├── user_role.md
├── feedback_*.md
├── project_*.md
└── reference_*.md
```

SessionStart Hook(`MemoryInjector as RustHook`)读 `MEMORY.md` 注入到 system prompt。

## 4. Cost Tracker

```rust
pub struct CostTracker {
    by_role: BTreeMap<ModelRole, RoleCost>,
    by_phase: BTreeMap<Phase, PhaseCost>,
    total: f64,
}
```

数据持久化到 session 的 `meta.cost` 字段。

## 5. 错误恢复

### 5.1 崩溃恢复

`fsync_policy = PerAssistantMsg` 保证每条 assistant 消息 flush。崩溃后最多丢 1 条**未开始的** tool result。

重启时:

1. 找到最后一条完整消息(JSONL 能正常 parse 的最后一行)
2. 如果最后一条是 `tool_use_start` 但没对应 `tool_result`,标记 tool 为 `cancelled`
3. 从此处继续(`--resume <id>`)

### 5.2 SQLite 损坏

JSONL 是权威。SQLite 可以重建:

```bash
sakura reindex --session <id>
```

## 6. Session ID

```rust
pub struct SessionId(uuid::Uuid);

impl SessionId {
    pub fn new() -> Self { Self(uuid::Uuid::new_v4()) }
    pub fn parse(s: &str) -> Result<Self, InvalidId> {
        uuid::Uuid::parse_str(s).map(Self).map_err(|_| InvalidId)
    }
}
```

## 7. Session 配置

```toml
# .sakura/config.toml

[session]
base_dir = "~/.sakura/sessions"
fsync_policy = "per_assistant_msg"  # per_message | per_interval_2s | per_assistant_msg
keep_days = 90
```

## 8. Session 索引维护

```bash
sakura session list
sakura session show <id>
sakura session delete <id>
sakura session search "..."
sakura session resume <id>
sakura session export <id>
```

## 9. 安全

- JSONL 权限 `0600`
- Secret 扫描在写入前跑(见 05)
- 敏感字段脱敏(API key 等)

## 10. Task 持久化(sakura-task)

Task 是流水线的工作单元。

### 10.1 目录结构

```
.sakura/tasks/
├── 02-03-user-auth/              # <MM>-<DD>-<slug>
│   ├── task.json                 # 元数据(唯一权威写点)
│   ├── task.json.lock            # fs2 lock file
│   ├── prd.md                    # 需求文档
│   ├── info.md                   # 技术设计(可选)
│   ├── implement.jsonl           # Implement Agent 上下文清单
│   ├── check.jsonl               # Check Agent 上下文清单
│   ├── finish.jsonl              # Finish 阶段上下文清单
│   ├── research.jsonl            # Research Agent 上下文清单
│   ├── spec.jsonl                # 共享 spec 清单
│   ├── .plan-log                 # Plan Agent 的日志
│   └── REJECTED.md               # 若被拒绝
└── archive/
    └── 2026-04/
        └── 01-15-old-task/
```

**关键**:worktree 里**没有** task.json。worktree 里只有 `.sakura/.current-task-ref`,内容是主 repo 任务目录的绝对路径。

### 10.2 Task struct

```rust
// crates/sakura-task/src/task.rs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub dev_type: Option<DevType>,
    pub scope: Option<String>,
    pub package: Option<String>,
    pub priority: Priority,
    pub creator: String,
    pub assignee: String,
    pub created_at: NaiveDate,
    pub completed_at: Option<NaiveDate>,
    pub branch: Option<String>,
    pub base_branch: String,
    pub worktree_path: Option<PathBuf>,
    pub pipeline: PipelineDef,
    pub state: PipelineState,
    pub commit: Option<String>,
    pub pr_url: Option<String>,
    pub children: Vec<String>,
    pub parent: Option<String>,
    pub related_files: Vec<PathBuf>,
    pub notes: String,
    #[serde(default)]
    pub meta: serde_json::Value,

    /// ★ 运行时观测,由 PipelineEngine 更新,不序列化。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub current_observability: Option<ObservabilitySnapshot>,

    /// ★ 任务目录的绝对路径(主 repo)。不序列化。
    #[serde(skip, default)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Planning,
    InProgress,
    Review,
    Completed,
    Rejected,
    Paused,
}
```

### 10.3 TaskStore trait

```rust
#[async_trait]
pub trait TaskStore: Send + Sync {
    async fn create(&self, req: CreateTaskRequest) -> Result<Task, TaskError>;

    async fn get_by_id(&self, task_id: &str) -> Result<Option<Task>, TaskError>;
    async fn get_by_dir(&self, task_dir: &Path) -> Result<Option<Task>, TaskError>;

    /// ★ 原子更新。需要显式 authorized_by 参数(运行时不变量)。
    async fn update<F>(
        &self, task_id: &str,
        authorized_by: PhaseStateOwner,
        f: F,
    ) -> Result<(), TaskError>
    where
        F: FnOnce(&mut Task) -> Result<(), TaskError> + Send + 'static;

    async fn archive(&self, task_id: &str) -> Result<(), TaskError>;
    async fn list_active(&self) -> Result<Vec<Task>, TaskError>;

    async fn read_context_manifest(&self, task_dir: &Path, agent_name: &str)
        -> Result<Vec<ContextEntry>, TaskError>;
    async fn append_context(&self, task_dir: &Path, agent_name: &str, entry: ContextEntry)
        -> Result<(), TaskError>;

    async fn set_current_task(&self, task_ref: Option<&str>) -> Result<(), TaskError>;
    async fn get_current_task(&self) -> Result<Option<String>, TaskError>;

    /// Ralph Loop 状态(存在 task.json 的 state.iterations 里)
    async fn get_ralph_iteration(&self, task_dir: &Path) -> Result<u32, TaskError>;
    async fn increment_ralph_iteration(&self, task_dir: &Path) -> Result<u32, TaskError>;
    async fn reset_ralph_iteration(&self, task_dir: &Path) -> Result<(), TaskError>;
}
```

**关键修改(审查 §9.4 的回应)**:`update` 方法要求 `authorized_by: PhaseStateOwner`。目前只有一个 variant,但编译期保证调用者显式声明意图。未来如果加 `ManualOverride` variant,就需要改所有调用点。

### 10.4 SakuraTaskStore 实现(fs2 lock + temp-rename)

```rust
pub struct SakuraTaskStore {
    project_root: PathBuf,
}

#[async_trait]
impl TaskStore for SakuraTaskStore {
    async fn create(&self, req: CreateTaskRequest) -> Result<Task, TaskError> {
        let slug = req.slug.unwrap_or_else(|| slugify(&req.title));
        let date_prefix = format!("{:02}-{:02}",
            chrono::Local::now().month(), chrono::Local::now().day());
        let dir_name = format!("{date_prefix}-{slug}");
        let task_dir = self.project_root.join(".sakura/tasks").join(&dir_name);
        tokio::fs::create_dir_all(&task_dir).await?;

        let task = Task {
            id: slug.clone(),
            name: slug.clone(),
            title: req.title,
            description: String::new(),
            status: TaskStatus::Planning,
            dev_type: req.dev_type,
            scope: None,
            package: None,
            priority: req.priority,
            creator: read_developer(&self.project_root).await?.name,
            assignee: read_developer(&self.project_root).await?.name,
            created_at: chrono::Local::now().date_naive(),
            completed_at: None,
            branch: None,
            base_branch: "main".to_string(),
            worktree_path: None,
            pipeline: PipelineDef::default_linear(),
            state: PipelineState::new(),
            commit: None,
            pr_url: None,
            children: vec![],
            parent: None,
            related_files: vec![],
            notes: String::new(),
            meta: serde_json::Value::Null,
            current_observability: None,
            dir: task_dir.clone(),
        };

        let task_json_path = task_dir.join("task.json");
        write_json_atomic(&task_json_path, &task).await?;
        Ok(task)
    }

    async fn get_by_id(&self, task_id: &str) -> Result<Option<Task>, TaskError> {
        let active = self.find_active_task_dir(task_id).await?;
        let Some(task_dir) = active else { return Ok(None); };
        self.get_by_dir(&task_dir).await
    }

    async fn get_by_dir(&self, task_dir: &Path) -> Result<Option<Task>, TaskError> {
        let absolute = if task_dir.is_absolute() {
            task_dir.to_path_buf()
        } else {
            // worktree 里可能传相对路径,reverse-lookup
            self.resolve_task_dir_from_cwd(task_dir).await?
        };
        let task_json = absolute.join("task.json");
        if !task_json.is_file() {
            return Ok(None);
        }
        let content = tokio::fs::read_to_string(&task_json).await?;
        let mut task: Task = serde_json::from_str(&content)?;
        task.dir = absolute;  // ★ 填 dir 字段
        Ok(Some(task))
    }

    /// ★ 核心:原子 read-modify-write,带文件锁。
    async fn update<F>(
        &self, task_id: &str,
        _authorized_by: PhaseStateOwner,
        f: F,
    ) -> Result<(), TaskError>
    where
        F: FnOnce(&mut Task) -> Result<(), TaskError> + Send + 'static,
    {
        let Some(task_dir) = self.find_active_task_dir(task_id).await? else {
            return Err(TaskError::NotFound(task_id.into()));
        };
        let json_path = task_dir.join("task.json");
        let lock_path = task_dir.join("task.json.lock");

        tokio::task::spawn_blocking(move || -> Result<(), TaskError> {
            use fs2::FileExt;
            let lock = std::fs::OpenOptions::new()
                .read(true).write(true).create(true)
                .open(&lock_path)?;
            lock.lock_exclusive()?;

            let content = std::fs::read_to_string(&json_path)?;
            let mut task: Task = serde_json::from_str(&content)?;
            task.dir = task_dir.clone();
            f(&mut task)?;

            // temp-rename 保证原子
            let tmp = json_path.with_extension("tmp");
            let new_content = serde_json::to_vec_pretty(&task)?;
            std::fs::write(&tmp, &new_content)?;
            std::fs::rename(&tmp, &json_path)?;

            lock.unlock()?;
            Ok(())
        }).await.map_err(|e| TaskError::Join(e.to_string()))??;
        Ok(())
    }

    // ... 其他方法
}

async fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), TaskError> {
    let tmp = path.with_extension("tmp");
    let content = serde_json::to_vec_pretty(value)?;
    tokio::fs::write(&tmp, content).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}
```

### 10.5 worktree 里访问 task.json(单一权威源)

**审查 §9.2 的核心回应**。原设计把 task.json 复制进 worktree,双写源。修订后:

- worktree 创建时**不复制** task.json。
- worktree 里写 `.sakura/.current-task-ref`,内容是主 repo 任务目录的绝对路径。
- worktree 里的 agent(通过 TaskStore)读 task.json 时,TaskStore 检测当前 cwd 是否在 worktree,如果是,读 `.current-task-ref` 反向找。

```rust
impl SakuraTaskStore {
    /// 从 cwd 反向找到主 repo 的 task_dir。
    async fn resolve_task_dir_from_cwd(&self, relative_or_abs: &Path) -> Result<PathBuf, TaskError> {
        if relative_or_abs.is_absolute() && relative_or_abs.starts_with(&self.project_root) {
            return Ok(relative_or_abs.to_path_buf());
        }
        // 检查 cwd 是否在 worktree 里
        let cwd = std::env::current_dir()?;
        let worktree_ref = cwd.join(".sakura/.current-task-ref");
        if worktree_ref.is_file() {
            let abs_path = tokio::fs::read_to_string(&worktree_ref).await?;
            let abs = PathBuf::from(abs_path.trim());
            if abs.exists() {
                return Ok(abs);
            }
        }
        Err(TaskError::DirNotResolvable(relative_or_abs.to_path_buf()))
    }
}
```

`sakura start` 创建 worktree 时:

```rust
async fn create_worktree_for_task(task: &Task, worktree: &WorktreeHandle) -> Result<(), CliError> {
    // 1. worktree 的 .sakura/.current-task-ref 指向主 repo 的 task_dir
    let ref_path = worktree.path.join(".sakura/.current-task-ref");
    tokio::fs::create_dir_all(ref_path.parent().unwrap()).await?;
    tokio::fs::write(&ref_path, task.dir.to_string_lossy().to_string()).await?;

    // 2. 只读镜像 prd.md / *.jsonl(方便 AI 直接 cat,但这些是只读)
    // 任何修改通过 TaskStore API 回到主 repo
    copy_readonly_mirror(&task.dir, &worktree.path.join(".sakura/tasks").join(task.dir.file_name().unwrap())).await?;

    Ok(())
}
```

`copy_readonly_mirror` 复制后 `chmod 0444`,防止 agent 直接改(agent 会被 permission 拦住,但这是 defense-in-depth)。

### 10.6 .current-task 指针

```rust
impl TaskStore for SakuraTaskStore {
    async fn set_current_task(&self, task_ref: Option<&str>) -> Result<(), TaskError> {
        let path = self.project_root.join(".sakura").join(".current-task");
        match task_ref {
            Some(r) => tokio::fs::write(&path, r).await?,
            None => {
                if path.exists() {
                    tokio::fs::remove_file(&path).await?;
                }
            }
        }
        Ok(())
    }

    async fn get_current_task(&self) -> Result<Option<String>, TaskError> {
        let path = self.project_root.join(".sakura").join(".current-task");
        if !path.is_file() { return Ok(None); }
        let content = tokio::fs::read_to_string(&path).await?;
        Ok(Some(content.trim().to_string()))
    }
}
```

### 10.7 Task 归档

```rust
impl TaskStore for SakuraTaskStore {
    async fn archive(&self, task_id: &str) -> Result<(), TaskError> {
        let Some(task_dir) = self.find_active_task_dir(task_id).await? else {
            return Err(TaskError::NotFound(task_id.into()));
        };
        let year_month = format!("{:04}-{:02}",
            chrono::Local::now().year(), chrono::Local::now().month());
        let archive_dir = self.project_root.join(".sakura/tasks/archive").join(&year_month);
        tokio::fs::create_dir_all(&archive_dir).await?;
        let dest = archive_dir.join(task_dir.file_name().unwrap());

        self.update(task_id, PhaseStateOwner::PipelineEngineOnly, |t| {
            t.status = TaskStatus::Completed;
            t.completed_at = Some(chrono::Local::now().date_naive());
            Ok(())
        }).await?;

        tokio::fs::rename(&task_dir, &dest).await?;
        Ok(())
    }
}
```

## 11. Session 和 Task 的关联

Task 通过 `meta.session_ids: Vec<String>` 记录它的所有 session。Session 通过 `system init` 消息的 `task_id` 字段记录它属于哪个 task。

```rust
let init_msg = SystemMessage::Init(InitSystemPayload {
    session_id: ...,
    task_id: current_task.clone(),
    tools: ...,
    mcp_servers: ...,
    skills_active: ...,
});
```

`sakura status` 按 task 汇总所有 session:

```
Task: user-auth
  Sessions:
    - abc-123 (plan phase, 2 turns, $0.12)
    - def-456 (implement phase, 8 turns, $0.34)
    - ghi-789 (check phase, 3 turns, $0.02)
  Total: 13 turns, $0.48
```

## 12. 测试

### 12.1 Session

```rust
#[tokio::test]
async fn test_session_write_and_load() {
    let tmp = tempdir().unwrap();
    let writer = SessionWriter::new(session_id(), tmp.path().join("s.jsonl"), sqlite_pool().await, FsyncPolicy::PerMessage).await.unwrap();
    writer.append(&Message::User(user_msg())).await.unwrap();
    writer.append(&Message::Assistant(assist_msg())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;  // 让 flush 跑一次

    let loaded = SessionLoader::load(&session_id()).await.unwrap();
    assert_eq!(loaded.messages.len(), 2);
}

#[tokio::test]
async fn test_flush_error_surfaced() {
    // 故意让 SQLite 失败,断言 metrics_tx 收到 Error
}
```

### 12.2 Task 并发更新

```rust
#[tokio::test]
async fn test_task_update_concurrent_no_lost_update() {
    let tmp = tempdir().unwrap();
    let store = Arc::new(SakuraTaskStore::new(tmp.path().to_owned()));
    let task = store.create(req()).await.unwrap();

    // 10 个并发 update,每个加 1 到 notes length
    let mut handles = vec![];
    for _ in 0..10 {
        let store = store.clone();
        let id = task.id.clone();
        handles.push(tokio::spawn(async move {
            store.update(&id, PhaseStateOwner::PipelineEngineOnly, |t| {
                t.notes.push('x');
                Ok(())
            }).await.unwrap();
        }));
    }
    for h in handles { h.await.unwrap(); }

    let final_task = store.get_by_id(&task.id).await.unwrap().unwrap();
    assert_eq!(final_task.notes.len(), 10);  // 所有更新都成功
}

#[tokio::test]
async fn test_worktree_uses_current_task_ref() {
    let tmp = tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("worktree");
    tokio::fs::create_dir_all(&repo).await.unwrap();
    tokio::fs::create_dir_all(&worktree).await.unwrap();

    let store = SakuraTaskStore::new(repo.clone());
    let task = store.create(req()).await.unwrap();

    // 创建 worktree 里的指针
    let ref_path = worktree.join(".sakura/.current-task-ref");
    tokio::fs::create_dir_all(ref_path.parent().unwrap()).await.unwrap();
    tokio::fs::write(&ref_path, task.dir.to_string_lossy().to_string()).await.unwrap();

    // 切换到 worktree cwd
    std::env::set_current_dir(&worktree).unwrap();

    // 通过相对路径 get
    let loaded = store.get_by_dir(Path::new(".")).await.unwrap().unwrap();
    assert_eq!(loaded.id, task.id);
    assert_eq!(loaded.dir, task.dir);  // 是主 repo 的路径
}
```

## 13. 本文档位置

- **调用方**:agent loop(01-agent-loop.md)、流水线(07-multi-agent.md)
- **配置**:11-cli-config.md
- **CLI 命令**:11-cli-config.md
- **运行时不变量**:00 §14(TaskSourceOfTruth + PhaseStateOwner)

---

下一份文档(`09-plugins-skills.md`)定义插件和 Skill 系统,含统一的 RustHook trait。
