# 07. Sakura Code · 多 Agent 协作

本文档规定 Sakura Code 如何支持多 agent 工作:fork subagent(一次性带 summary)、常驻 teammate(进程内 mailbox)、swarm 模式(磁盘任务板),**以及流水线模式(Phase Pipeline,本次融合新增)**。它也详细规定 agent 间消息传递、任务生命周期、按 agent 的模型路由。

**本次修订要点**(回应审查 §8):

- **Swarm 和 Pipeline 彻底分家**(§1):`.sakura/swarm/` vs `.sakura/tasks/`,两种目录结构、两套 CLI、两套类型。
- **Canonical 6-phase linear pipeline**(§5.3):Research → Plan → Implement → Check → Finish → CreatePr。删除 Brainstorm(并入 Plan)、Debug(并入 Check 的 Ralph Loop)、RecordSession(移到 SessionEnd hook)。
- **`Task.dir` 字段显式化**(§5.6):加到 Task struct,通过 `#[serde(skip)]` 不写入 task.json。
- **默认不 spawn dispatch agent**(§10):`sakura start` 直接跑 PipelineEngine;`--dispatch-compat` 是 opt-in。
- **PhaseStateOwner 不变量在 PipelineState 上具体化**(§5.4):`advance` 是唯一写点,`observe_subagent_phase_advance` 返回 request 不直接写。
- **AgentRole::Human 的精确定义**(§1.1):流水线不默认含 Brainstorm phase;如果用户配置自定义 Human phase,engine 暂停并通过 TUI 收集输入。
- **AiPlanAgent 通过 `complete_structured` 调用 provider**(§8):不再偷 API。

---

## 1. 四种协作模式

| 模式 | 形态 | 生命周期 | 隔离 | 典型用例 |
|------|------|---------|------|---------|
| **Fork Subagent** | 一次性 fork 子 agent | 完成就销毁 | DelegatedCapability | 探索未知代码、调研某个问题 |
| **Teammate** | 常驻进程内 agent | 和 session 等长 | DelegatedCapability + mailbox | 长期角色扮演(比如 code reviewer) |
| **Swarm** | 磁盘任务板 + 多 agent claim | 跨 session | 文件系统 + SQLite claim | 大型并发短任务(比如给 100 个文件加注释) |
| **Phase Pipeline** ★ | 按 phase 顺序执行的多 agent 链 | 一个长任务 | worktree + registry | 完整 feature 开发(plan → implement → PR) |

前三种是 **session 内**协作(同一 `QueryEngine`,fork subagent);Phase Pipeline 是 **session 间**协作(N 个独立 `QueryEngine`,通过文件系统通信)。

### 1.1 Swarm vs Pipeline:目录分家

原设计里 `.sakura/tasks/` 同时承载 Swarm 和 Pipeline 数据,语义冲突。本次修订彻底分家:

```
project_root/
├── .sakura/
│   ├── tasks/              # ★ 仅用于 Pipeline(长任务,一个 task 一个目录)
│   │   ├── 02-03-user-auth/
│   │   │   ├── task.json
│   │   │   ├── prd.md
│   │   │   ├── implement.jsonl
│   │   │   └── ...
│   │   └── archive/
│   └── swarm/              # ★ 仅用于 Swarm(短任务板)
│       ├── board.sqlite    # 原子 claim,WAL 模式
│       └── tasks/
│           ├── task-001.md
│           └── task-002.md
```

CLI 完全不同:

- `sakura task <subcmd>` / `sakura plan` / `sakura start` 操作 `.sakura/tasks/`。
- `sakura swarm <subcmd>` 操作 `.sakura/swarm/`(未来引入,1.0 不必有)。

类型:

- `sakura_task::Task` ← Pipeline 任务
- `sakura_swarm::SwarmTask` ← Swarm 任务(不同 crate,避免混淆)

### 1.2 Human phase 的精确定义

删除默认 `Brainstorm` phase 后,`AgentRole::Human` 不在 canonical 流水线里出现。但保留 role 是为了**可扩展**:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Research,
    Plan,
    Implement,
    Check,
    Finish,
    Debug,       // 仍然保留 AgentRole,但不作为 canonical phase(作为 ralph 内部状态)
    Human,       // 暂停等人工
    Script,      // 无 AI 的脚本 phase
}
```

如果用户自定义流水线加入 `Human` phase:

```yaml
# .sakura/pipeline.yaml(可选,覆盖默认 linear)
phases:
  - index: 1
    phase: research
  - index: 2
    phase: human_review      # 暂停等人工 review
  - index: 3
    phase: plan
  - index: 4
    phase: implement
  # ...
```

`AgentFactory` 遇到 `AgentRole::Human` 时不 spawn agent,而是:

```rust
impl AgentFactory for SakuraAgentFactory {
    async fn spawn(&self, role: AgentRole, ..., context: AgentContext)
        -> Result<AgentHandle, PipelineError>
    {
        match role {
            AgentRole::Human => {
                // 发 NeedsHumanInput 事件,等 TUI/CLI 的用户输入
                let (answer_tx, answer_rx) = oneshot::channel();
                self.event_tx.send(SessionEvent::NeedsHumanInput {
                    phase: context.phase,
                    prompt: context.prompt.clone(),
                    reply: answer_tx,
                }).await?;
                let answer = tokio::time::timeout(Duration::from_secs(3600), answer_rx).await??;
                Ok(AgentHandle::from_human(answer))
            }
            AgentRole::Script => Ok(AgentHandle::script_stub(role, context)),
            _ => Ok(AgentHandle::from_engine(self.spawn_engine(role, context).await?)),
        }
    }
}
```

审查说"Human 怎么 spawn"问题得以解决:显式阻塞,不伪装成 AI。

## 2. Fork Subagent 模式

### 2.1 API

```rust
// 通过 Task tool 或 Agent tool
let summary = ctx.fork_subagent(SubagentConfig {
    subagent_type: "general-purpose",
    prompt: "Find all places that call the auth middleware".into(),
    scope: parent_scope.clone().with_cwd(project_root),
    model_role: Some(ModelRole::Research),
}).await?;
```

### 2.2 实现

在 `QueryEngine::fork_subagent`(见 01-agent-loop.md §9),受 `DelegatedCapability` 约束。

## 3. Teammate 模式

### 3.1 API

```rust
let reviewer = ctx.teammates.create(TeammateConfig {
    name: "reviewer",
    persona: include_str!("personas/reviewer.md").into(),
    model_role: ModelRole::Advisor,
    mailbox_size: 100,
    delegated_capability: DelegatedCapability { /* 父 scope 的子集 */ },
}).await?;

ctx.send_message(&reviewer, "Please review my latest diff").await?;
let reply = ctx.receive_message(&reviewer).await?;
```

### 3.2 Mailbox

每个 teammate 有一个 mailbox(JSONL 文件 + 内存队列):

```rust
pub struct Teammate {
    name: String,
    engine: Arc<QueryEngine>,
    mailbox_in: mpsc::Sender<AgentMessage>,
    mailbox_out: mpsc::Receiver<AgentMessage>,
    writer: Arc<MailboxWriter>,
}
```

## 4. Swarm 模式

### 4.1 原理

`.sakura/swarm/` 是一个磁盘任务板。每个任务是一个文件:

```
.sakura/swarm/
├── board.sqlite        # WAL mode, BEGIN IMMEDIATE for claims
└── tasks/
    ├── task-001.md     # 任务描述 + 结果
    ├── task-002.md
    └── ...
```

### 4.2 原子 claim

用 SQLite 的 `BEGIN IMMEDIATE` 做原子 claim:

```rust
pub struct SwarmBoard {
    db: Arc<SqlitePool>,
}

impl SwarmBoard {
    pub async fn claim_task(&self, agent_id: &str) -> Result<Option<SwarmTask>, SwarmError> {
        let mut tx = self.db.begin_immediate().await?;
        let task = sqlx::query_as!(
            SwarmTaskRow,
            "SELECT id, input_path FROM swarm_tasks WHERE status = 'pending' LIMIT 1"
        ).fetch_optional(&mut *tx).await?;
        if let Some(task) = task {
            sqlx::query!(
                "UPDATE swarm_tasks SET status = 'in_progress', claimed_by = ?, claimed_at = ? WHERE id = ?",
                agent_id, chrono::Utc::now(), task.id
            ).execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(Some(SwarmTask::from_row(task)))
        } else {
            tx.rollback().await?;
            Ok(None)
        }
    }
}
```

## 5. Phase Pipeline 模式(核心)

### 5.1 为什么需要 Pipeline

对比前三种模式:

| 模式 | 问题 |
|------|------|
| Fork | 子 agent 跑完就销毁——没法"继续"。适合一次性查询。 |
| Teammate | 常驻但占 session 里的 context——长任务还是同一个 session 的上下文问题。 |
| Swarm | 多 agent 并发 claim 任务——但单个任务内部还是单 agent。 |

**Pipeline 解决**:一个大任务("加 JWT auth")切 6 个 phase,每个 phase 一个新 agent(新 session、新 context)。

### 5.2 架构

```
┌────────────────────────────────────────────────────┐
│          PipelineEngine                             │
│                                                     │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐          │
│  │ Research │→ │  Plan    │→ │ Implement│→ ...     │
│  │  Agent   │  │  Agent   │  │  Agent   │          │
│  │ (Sonnet) │  │ (Opus)   │  │ (Sonnet) │          │
│  └──────────┘  └──────────┘  └──────────┘          │
│                                                     │
│  每个 agent 是独立 QueryEngine(embedding=Pipeline) │
│  PhaseRunner 包装 QueryEngine,发 Phase 事件         │
│  状态通过 task.json(主 repo,fs2 lock) + *.jsonl   │
│  worktree 保证文件隔离(三层)                       │
└────────────────────────────────────────────────────┘
```

### 5.3 Canonical 6-phase

```rust
// crates/sakura-pipeline/src/lib.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Research,    // index 1
    Plan,        // index 2
    Implement,   // index 3
    Check,       // index 4
    Finish,      // index 5
    CreatePr,    // index 6
}

impl Phase {
    pub fn agent_role(self) -> AgentRole {
        match self {
            Phase::Research => AgentRole::Research,
            Phase::Plan => AgentRole::Plan,
            Phase::Implement => AgentRole::Implement,
            Phase::Check => AgentRole::Check,
            Phase::Finish => AgentRole::Finish,
            Phase::CreatePr => AgentRole::Script,
        }
    }

    pub fn default_timeout(self) -> Option<u64> {
        match self {
            Phase::Research => Some(10 * 60),
            Phase::Plan => Some(10 * 60),
            Phase::Implement => Some(30 * 60),
            Phase::Check => Some(15 * 60),
            Phase::Finish => Some(15 * 60),
            Phase::CreatePr => Some(5 * 60),
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Phase::Research => 1,
            Phase::Plan => 2,
            Phase::Implement => 3,
            Phase::Check => 4,
            Phase::Finish => 5,
            Phase::CreatePr => 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Research,
    Plan,
    Implement,
    Check,
    Finish,
    Debug,     // 用于 Check phase 内部的 Ralph Loop 重试;不是 canonical phase
    Human,     // 用户自定义流水线时用
    Script,    // CreatePr / RecordSession 等
}

impl AgentRole {
    pub fn canonical_name(self) -> &'static str {
        match self {
            Self::Research => "research",
            Self::Plan => "plan",
            Self::Implement => "implement",
            Self::Check => "check",
            Self::Finish => "finish",
            Self::Debug => "debug",
            Self::Human => "human",
            Self::Script => "script",
        }
    }

    pub fn primary_phase(self) -> Phase {
        match self {
            Self::Research => Phase::Research,
            Self::Plan => Phase::Plan,
            Self::Implement => Phase::Implement,
            Self::Check | Self::Debug => Phase::Check,
            Self::Finish => Phase::Finish,
            Self::Script => Phase::CreatePr,
            Self::Human => Phase::Plan,  // human 默认落到 Plan 位置
        }
    }
}
```

### 5.4 PipelineState(PhaseStateOwner 不变量的具体化)

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineState {
    pub current: u32,       // 当前 phase 索引
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub iterations: HashMap<u32, u32>,  // Ralph Loop 计数
}

impl PipelineState {
    pub fn new() -> Self {
        Self { current: 0, started_at: None, iterations: HashMap::new() }
    }

    pub fn current_phase(&self, def: &PipelineDef) -> Option<Phase> {
        def.phases.iter().find(|e| e.index == self.current).map(|e| e.phase)
    }

    /// 由 PipelineEngine 调用的唯一推进入口。
    /// 对应 00 §14.1 的 PhaseStateOwner::PipelineEngineOnly。
    pub fn advance(
        &mut self, def: &PipelineDef,
        _authorized_by: PhaseStateOwner,  // 编译期哨兵
    ) -> Result<Phase, PipelineError> {
        let next = self.current + 1;
        let entry = def.phases.iter().find(|e| e.index == next)
            .ok_or(PipelineError::AlreadyFinished)?;
        self.current = next;
        self.started_at = Some(Utc::now());
        Ok(entry.phase)
    }

    /// 系统级观察 Hook:不直接写,返回一个 request。
    /// 由 PipelineEngine 根据 request 决定是否调用 advance()。
    pub fn observe_subagent_phase_advance(
        &self,
        def: &PipelineDef,
        observed_role: AgentRole,
    ) -> Option<PhaseAdvanceRequest> {
        if matches!(observed_role, AgentRole::Debug | AgentRole::Research | AgentRole::Human) {
            return None;
        }
        let next = def.phases.iter()
            .find(|e| e.index > self.current && e.phase.agent_role() == observed_role)?;
        Some(PhaseAdvanceRequest {
            task_dir: PathBuf::new(),  // caller 填
            new_phase: next.phase,
            reason: AdvanceReason::SubagentInvoked(observed_role),
        })
    }

    pub fn increment_iteration(&mut self) -> u32 {
        let count = self.iterations.entry(self.current).or_insert(0);
        *count += 1;
        *count
    }
}
```

### 5.5 PipelineDef

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineDef {
    pub phases: Vec<PhaseEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseEntry {
    pub index: u32,
    pub phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<u32>>,
}

impl PipelineDef {
    /// Canonical 6-phase linear pipeline。
    pub fn default_linear() -> Self {
        Self {
            phases: vec![
                PhaseEntry { index: 1, phase: Phase::Research, depends_on: None },
                PhaseEntry { index: 2, phase: Phase::Plan, depends_on: Some(vec![1]) },
                PhaseEntry { index: 3, phase: Phase::Implement, depends_on: Some(vec![2]) },
                PhaseEntry { index: 4, phase: Phase::Check, depends_on: Some(vec![3]) },
                PhaseEntry { index: 5, phase: Phase::Finish, depends_on: Some(vec![4]) },
                PhaseEntry { index: 6, phase: Phase::CreatePr, depends_on: Some(vec![5]) },
            ],
        }
    }
}
```

### 5.6 Task(含 `dir` 字段)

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

    /// ★ 新增:运行时观测信息。由 PipelineEngine 更新,不序列化。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub current_observability: Option<ObservabilitySnapshot>,

    /// ★ 新增:任务目录的绝对路径。不序列化(dir 是存储位置的函数)。
    /// 由 TaskStore 在 load 时填入。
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
    Paused,       // ★ 新增:用户显式 cancel 或 timeout 但保留状态
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservabilitySnapshot {
    pub current_phase: Phase,
    pub current_tool: Option<String>,
    pub current_tool_args_hash: String,
    pub ralph_iteration: Option<u32>,
    pub last_event_at: DateTime<Utc>,
    pub tokens_consumed_this_phase: u64,
    pub cost_this_phase: f64,
}
```

## 6. PipelineEngine

```rust
// crates/sakura-pipeline/src/engine.rs

pub struct PipelineEngine {
    pub task_id: String,
    pub task_store: Arc<dyn TaskStore>,
    pub def: PipelineDef,
    pub worktree: WorktreeHandle,
    pub registry: Arc<Registry>,
    pub agent_factory: Box<dyn AgentFactory>,
    pub event_tx: mpsc::Sender<SessionEvent>,
    pub phase_advance_rx: mpsc::Receiver<PhaseAdvanceRequest>,
}

impl PipelineEngine {
    pub async fn run_to_completion(&mut self) -> Result<(), PipelineError> {
        loop {
            // 1. 推进到下一 phase(唯一写点)
            let phase = {
                let mut task = self.task_store.get_by_id(&self.task_id).await?
                    .ok_or(PipelineError::TaskNotFound)?;
                let phase = match task.state.advance(&self.def, PhaseStateOwner::PipelineEngineOnly) {
                    Ok(p) => p,
                    Err(PipelineError::AlreadyFinished) => return Ok(()),
                    Err(e) => return Err(e),
                };
                // 写回
                self.task_store.update(&self.task_id, PhaseStateOwner::PipelineEngineOnly, |t| {
                    t.state = task.state.clone();
                    Ok(())
                }).await?;
                phase
            };

            self.emit_phase_start(phase).await;

            // 2. Script-type phase
            if matches!(phase, Phase::CreatePr) {
                self.run_script_phase(phase).await?;
                self.emit_phase_end(phase, PhaseOutcome::Success).await;
                continue;
            }

            // 3. AI-type phase
            let role = phase.agent_role();
            let context = self.prepare_context(role).await?;
            let (advance_tx, mut advance_rx) = mpsc::channel(16);

            let runner = PhaseRunner::new(
                self.agent_factory.spawn(role, &self.worktree.path, context).await?,
                phase,
                advance_tx.clone(),
            );
            self.registry.add_agent(runner.agent_entry()).await?;

            // 4. 启动 runner,同时监听 advance 请求
            let runner_task = tokio::spawn(async move {
                runner.run().await
            });

            let mut pending_advances = Vec::new();
            loop {
                tokio::select! {
                    biased;
                    result = &mut Box::pin(runner_task.as_mut()) => {
                        let outcome = result.map_err(|e| PipelineError::PhaseKilled {
                            phase, reason: e.to_string(),
                        })??;
                        self.registry.remove_by_id(&runner.agent_id()).await?;
                        self.emit_phase_end(phase, outcome.clone()).await;

                        // 应用 Hook 的 advance request(由 engine 决定写)
                        for req in pending_advances {
                            self.maybe_apply_advance(req).await?;
                        }

                        match outcome {
                            PhaseOutcome::Success => break,
                            PhaseOutcome::Failed(reason) => {
                                return Err(PipelineError::PhaseFailed { phase, reason });
                            }
                            PhaseOutcome::Timeout => {
                                return Err(PipelineError::PhaseTimeout { phase });
                            }
                        }
                    }
                    Some(req) = advance_rx.recv() => {
                        pending_advances.push(req);
                    }
                }
            }
        }
        Ok(())
    }

    /// Hook 请求 advance 时,engine 判断是否真的推进。
    /// 规则:如果请求的 phase > 当前 phase,并且符合 depends_on,就推进;否则忽略。
    async fn maybe_apply_advance(&self, req: PhaseAdvanceRequest) -> Result<(), PipelineError> {
        let task = self.task_store.get_by_id(&self.task_id).await?
            .ok_or(PipelineError::TaskNotFound)?;
        if req.new_phase.index() <= task.state.current {
            return Ok(());  // 老请求,跳过
        }
        // engine 是唯一写者
        self.task_store.update(&self.task_id, PhaseStateOwner::PipelineEngineOnly, |t| {
            t.state.current = req.new_phase.index();
            t.state.started_at = Some(Utc::now());
            Ok(())
        }).await?;
        Ok(())
    }
}
```

### 6.1 PipelineError

```rust
#[derive(thiserror::Error, Debug)]
pub enum PipelineError {
    #[error("pipeline already finished")]
    AlreadyFinished,
    #[error("task not found")]
    TaskNotFound,
    #[error("phase {phase:?} failed: {reason}")]
    PhaseFailed { phase: Phase, reason: String },
    #[error("phase {phase:?} timed out")]
    PhaseTimeout { phase: Phase },
    #[error("phase {phase:?} killed: {reason}")]
    PhaseKilled { phase: Phase, reason: String },
    #[error("no model configured for role {0:?}")]
    NoModelForRole(AgentRole),
    #[error("worktree: {0}")]
    Worktree(#[from] WorktreeError),
    #[error("task: {0}")]
    Task(#[from] TaskError),
    #[error("registry: {0}")]
    Registry(#[from] RegistryError),
    #[error("agent factory: {0}")]
    AgentFactory(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}
```

## 7. AgentFactory

```rust
#[async_trait]
pub trait AgentFactory: Send + Sync {
    async fn spawn(
        &self, role: AgentRole, worktree: &Path, context: AgentContext,
    ) -> Result<AgentHandle, PipelineError>;
}

pub struct AgentHandle {
    pub id: String,
    pub pid: Option<u32>,           // Subprocess backing 有 pid
    pub session_id: Option<String>,
    pub log_file: PathBuf,
    pub backing: AgentBacking,
}

pub enum AgentBacking {
    InProcess { handle: JoinHandle<PhaseOutcome>, cancel: CancellationToken },
    Subprocess { child: tokio::process::Child },
    HumanPending(oneshot::Sender<HumanAnswer>),
    Script,
}

pub struct AgentContext {
    pub task_dir: PathBuf,          // 主 repo 的任务目录(TaskSourceOfTruth)
    pub worktree_path: PathBuf,
    pub phase: Phase,
    pub prd_content: Option<String>,
    pub injected_files: Vec<InjectedFile>,
    pub prompt: String,
}
```

## 8. Plan Agent 的拒绝权

```rust
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum RequirementVerdict {
    Accept,
    Reject(RejectionReason),
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RejectionReason {
    pub category: RejectionCategory,
    pub details: String,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RejectionCategory {
    UnclearOrVague,
    IncompleteInformation,
    OutOfScope,
    PotentiallyHarmful,
    TooLarge,
}

#[async_trait]
pub trait PlanAgent: Send + Sync {
    async fn evaluate(&self, req: &str) -> Result<RequirementVerdict, PlanError>;
    async fn execute_plan(
        &self, req: &str, task: &mut Task, verdict: &RequirementVerdict,
    ) -> Result<(), PlanError>;
}

pub struct AiPlanAgent {
    pub provider: Arc<dyn ModelProvider>,
    pub model: String,
    pub task_store: Arc<dyn TaskStore>,
}

#[async_trait]
impl PlanAgent for AiPlanAgent {
    async fn evaluate(&self, req: &str) -> Result<RequirementVerdict, PlanError> {
        let prompt = format!(
            include_str!("prompts/plan_evaluator.md"),
            requirement = req,
        );
        let schema = schemars::schema_for!(RequirementVerdict);
        // ★ 使用 trait 的 complete_structured,不再偷 API
        let verdict: RequirementVerdict = self.provider
            .complete_structured(&prompt, &schema, &self.model)
            .await?;
        Ok(verdict)
    }

    async fn execute_plan(
        &self, req: &str, task: &mut Task, verdict: &RequirementVerdict,
    ) -> Result<(), PlanError> {
        match verdict {
            RequirementVerdict::Reject(reason) => {
                task.status = TaskStatus::Rejected;
                let rejected_md = format!(
                    "# Plan Rejected\n\n## Reason\n{:?}\n\n## Details\n{}\n\n## Suggestions\n{}",
                    reason.category, reason.details,
                    reason.suggestions.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n"),
                );
                tokio::fs::write(task.dir.join("REJECTED.md"), rejected_md).await?;
                Ok(())
            }
            RequirementVerdict::Accept => {
                // 正常流程:调 research agent、写 prd.md、配置 jsonl 等
                self.run_plan_workflow(req, task).await?;
                Ok(())
            }
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum PlanError {
    #[error("provider: {0}")]
    Provider(#[from] ProviderError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("task: {0}")]
    Task(#[from] TaskError),
}
```

## 9. Ralph Loop(检查阶段的自验证)

`RalphVerifier` 作为 `RustHook` impl(见 01 §15.2、09 §10)。核心:

```rust
pub struct RalphVerifier {
    pub worktree_config: WorktreeConfig,
    pub task_store: Arc<dyn TaskStore>,
    pub max_iterations: u32,
}

impl RalphVerifier {
    async fn run_verify_commands(
        &self, worktree: &Path, phase: Phase,
    ) -> Result<(bool, String), VerifierError> {
        // 优先用 per-phase verify(如 verify_per_phase.check)
        let commands = self.worktree_config
            .verify_per_phase
            .get(phase.agent_role().canonical_name())
            .cloned()
            .unwrap_or_else(|| self.worktree_config.verify.clone());
        for cmd in &commands {
            let output = tokio::process::Command::new("sh")
                .arg("-c").arg(cmd)
                .current_dir(worktree)
                .output().await?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let error = if !stderr.is_empty() { stderr } else { stdout };
                let truncated = if error.len() > 1000 {
                    format!("{}\n...(truncated)", &error[..1000])
                } else {
                    error.to_string()
                };
                return Ok((false, format!("Command failed: {cmd}\n{truncated}")));
            }
        }
        Ok((true, "all verify commands passed".into()))
    }
}
```

详见 01 §15.2 的 `RustHook` 实现。

## 10. 流水线 CLI 入口(默认不 spawn dispatch agent)

```bash
# 1. 创建任务
sakura plan --name user-auth --type backend --requirement "Add JWT auth"
# → plan agent 评估 + 创建 .sakura/tasks/02-03-user-auth/
# → 写 prd.md, implement.jsonl, check.jsonl
# → 如果 reject,写 REJECTED.md

# 2. 启动流水线(默认 native PipelineEngine)
sakura start .sakura/tasks/02-03-user-auth
# → 创建 worktree
# → PipelineEngine 原生编排(没有 dispatch agent)

# 2.1 兼容模式(可选,debug 用)
sakura start .sakura/tasks/02-03-user-auth --dispatch-compat
# → 创建 worktree
# → spawn 一个 dispatch agent 模拟 Trellis 行为

# 3. 查看状态
sakura status
# → 列所有活跃 agent

# 4. 清理
sakura cleanup feature/user-auth
# → 归档 task、删 worktree
```

### 10.1 决策说明

审查 §8.5 指出"start 是启动 dispatch agent 还是直接 PipelineEngine"不清楚。修订决策:

- **默认 native**:`sakura-pipeline::PipelineEngine` 直接编排 PhaseRunner,每个 phase spawn 一个 QueryEngine。没有 dispatch agent,节省 1 个 Opus 调用的钱。
- **`--dispatch-compat`**:明确 opt-in,用于:(a)调试想看 dispatch 决策;(b)某些场景 dispatch agent 有价值(动态决定下一 phase)。
- 文档写清楚两种模式的差异。

## 11. 状态监控

```rust
pub async fn cmd_status(args: StatusArgs) -> Result<(), CliError> {
    let registry = Registry::open(&project_root, &developer)?;
    let agents = registry.list().await?;

    for agent in agents {
        println!("Agent: {} (PID {:?}) [{}]",
            agent.id, agent.pid, agent.platform);
        println!("  Task:     {}", agent.task_dir.display());
        println!("  Worktree: {}", agent.worktree_path.display());

        let task = task_store.get_by_dir(&agent.task_dir).await?;
        if let Some(t) = task {
            if let Some(current_phase) = t.state.current_phase(&t.pipeline) {
                println!("  Phase:    {}/{} ({:?})",
                    t.state.current, t.pipeline.phases.len(), current_phase);
            }
            if let Some(obs) = &t.current_observability {
                println!("  Tool:     {}", obs.current_tool.as_deref().unwrap_or("(idle)"));
                println!("  Tokens:   {}", obs.tokens_consumed_this_phase);
                println!("  Cost:     ${:.2}", obs.cost_this_phase);
                if let Some(iter) = obs.ralph_iteration {
                    println!("  Ralph:    iter {iter}");
                }
            }
        }

        if Registry::is_alive(&agent).await {
            println!("  Status:   running");
        } else {
            println!("  Status:   dead (PID not found)");
        }
        println!();
    }
    Ok(())
}
```

## 12. 四种模式的组合

四种模式**可以组合**:

- 流水线中的 implement phase 里,AI agent 可以 fork subagent 做探索。
- 流水线中的 research phase 里,AI agent 可以 spawn teammate 作为 advisor。
- 流水线里的 check phase 可以 spawn swarm 并发跑所有测试文件。

**流水线是外层**;fork/teammate/swarm 是内层。

## 13. 测试

### 13.1 流水线 happy-path

```rust
#[tokio::test]
async fn test_full_pipeline_happy_path() {
    let harness = TestHarness::new().await;
    let task = harness.create_task("user-auth", DevType::Backend).await;

    harness.provider.expect_phase(Phase::Research, research_output());
    harness.provider.expect_phase(Phase::Plan, plan_output());
    harness.provider.expect_phase(Phase::Implement, implement_output());
    harness.provider.expect_phase(Phase::Check, check_pass_output());
    harness.provider.expect_phase(Phase::Finish, finish_output());

    let mut engine = PipelineEngine::new(
        task.id.clone(),
        harness.worktree.clone(),
        harness.registry.clone(),
        harness.task_store.clone(),
        harness.agent_factory(),
        harness.event_tx.clone(),
    );
    engine.run_to_completion().await.unwrap();

    let final_task = harness.task_store.get_by_id(&task.id).await.unwrap().unwrap();
    assert_eq!(final_task.state.current, 6);
    assert_eq!(final_task.status, TaskStatus::Review);
}
```

### 13.2 Plan 拒绝

```rust
#[tokio::test]
async fn test_plan_reject_vague() {
    let harness = TestHarness::new().await;
    harness.provider.expect_structured(RequirementVerdict::Reject(RejectionReason {
        category: RejectionCategory::UnclearOrVague,
        details: "Requirement too vague".into(),
        suggestions: vec!["Specify which endpoint".into()],
    }));

    let plan_agent = AiPlanAgent { provider: harness.provider.clone(), model: "claude-opus-4-7".into(), task_store: harness.task_store.clone() };
    let verdict = plan_agent.evaluate("make it faster").await.unwrap();
    assert!(matches!(verdict, RequirementVerdict::Reject(_)));
}
```

### 13.3 Ralph Loop 多次迭代

```rust
#[tokio::test]
async fn test_ralph_loop_lint_fails_then_passes() {
    let mut harness = TestHarness::new().await;
    harness.worktree_config.verify = vec!["sh -c 'exit $LINT_STATUS'".into()];

    harness.env("LINT_STATUS", "1");
    let v1 = harness.verifier.verify(&ctx_with_iter(1)).await.unwrap();
    assert!(matches!(v1, VerifierDecision::Deny { .. }));

    let v2 = harness.verifier.verify(&ctx_with_iter(2)).await.unwrap();
    assert!(matches!(v2, VerifierDecision::Deny { .. }));

    harness.env("LINT_STATUS", "0");
    let v3 = harness.verifier.verify(&ctx_with_iter(3)).await.unwrap();
    assert!(matches!(v3, VerifierDecision::Allow { .. }));
}
```

### 13.4 PhaseStateOwner 不变量测试

```rust
#[tokio::test]
async fn test_hook_cannot_write_phase_directly() {
    let store = SakuraTaskStore::new(tmp_path());
    let task = store.create(req()).await.unwrap();

    // Hook 的 handle() 只能返回 HookEffect
    let hook = SakuraContextInjector::new_for_test();
    let effect = hook.handle(pre_tool_use_event(implement_invocation(), Some(&pipeline_ctx(&task)))).await.unwrap();
    match effect {
        HookEffect::RewriteInvocation(_) | HookEffect::ObserveOnly => {}
        HookEffect::RequestPhaseAdvance(req) => {
            // OK: hook 只能 request
            assert_eq!(req.new_phase, Phase::Implement);
        }
        _ => panic!("hook should only observe/rewrite/request"),
    }

    // 验证:Hook 没有直接 update task.json(通过检查 state.current 没变)
    let reloaded = store.get_by_id(&task.id).await.unwrap().unwrap();
    assert_eq!(reloaded.state.current, task.state.current);
}

#[tokio::test]
async fn test_only_engine_writes_phase() {
    let store = SakuraTaskStore::new(tmp_path());
    let mut task = store.create(req()).await.unwrap();

    // 直接试图绕过:compile error(需要 PhaseStateOwner 参数)
    // task.state.advance(&def) <- doesn't compile, missing param

    // 合法调用
    task.state.advance(&def(), PhaseStateOwner::PipelineEngineOnly).unwrap();
    assert_eq!(task.state.current, 1);
}
```

### 13.5 Swarm / Pipeline 分家测试

```rust
#[tokio::test]
async fn test_swarm_and_pipeline_dont_share_dir() {
    let root = tmp_path();
    tokio::fs::create_dir_all(root.join(".sakura/tasks")).await.unwrap();
    tokio::fs::create_dir_all(root.join(".sakura/swarm/tasks")).await.unwrap();

    let task_store = SakuraTaskStore::new(root.clone());
    let swarm = SwarmBoard::new(root.join(".sakura/swarm/board.sqlite")).await.unwrap();

    // task_store 只看 .sakura/tasks/
    let pipe_task = task_store.create(req()).await.unwrap();
    assert!(pipe_task.dir.starts_with(root.join(".sakura/tasks")));

    // swarm 只看 .sakura/swarm/
    let swarm_task = swarm.create_task(swarm_req()).await.unwrap();
    assert!(swarm_task.input_path.starts_with(root.join(".sakura/swarm/tasks")));

    // 各自列表互不干扰
    assert_eq!(task_store.list_active().await.unwrap().len(), 1);
    assert_eq!(swarm.list_pending().await.unwrap().len(), 1);
}
```

## 14. 本文档位置

- **底层**:agent loop(01-agent-loop.md)、tool 系统(03-tool-system.md)
- **状态存储**:session-memory(08-session-memory.md)
- **CLI 入口**:cli-config(11-cli-config.md)
- **crate 细节**:project-structure(12-project-structure.md)
- **融合详细讨论**:15-fusion-design.md
- **运行时不变量**:00 §14

---

下一份文档(`08-session-memory.md`)定义 session 持久化,含 `task.json` 单一权威源、`.current-task-ref` 指针、fs2 锁 + temp-rename。
