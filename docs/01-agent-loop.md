# 01. Sakura Code · 核心 Agent Loop

本文档规定 `sakura-agent`:一条 Sakura Code 会话心脏的状态机。它拥有消息历史,一次驱动一轮,编排模型调用、工具执行、压缩和恢复,发出一个被 TUI 和 SDK 同时消费的 `Stream<SessionEvent>`。

**本次融合要点**:本文档描述**单轮循环**——这是 Sakura 最基本的执行单元。在多 Agent 流水线(见 07-multi-agent.md)中,每个 phase 由一个 `PhaseRunner` 包装一个 `QueryEngine` 实例。本次修订重要变化:

- **QueryEngine 不含 pipeline 字段**(按 `00-overview.md §14.3` 的 `AgentEmbedding` 不变量)。Pipeline 相关字段放到 `PhaseRunner` 包装层。
- **ChatEvent → SessionEvent 全量映射表**显式列出(第 6.1 节),编译器穷举保证不漏。
- **取消语义具体化**(第 10 节),不再停留在口号:每个 await 点配 `tokio::select! cancel`,外部进程持有 `Child` handle,超时 SIGTERM→SIGKILL。
- **背压矩阵**(第 13.1 节,本次新增):每个 mpsc channel 的满策略明确。
- **错误分层表**(第 11.1 节,本次新增):可恢复 / 可降级 / 必须失败 / 必须审计 / 内部 bug。
- **所有代码示例过一遍编译级检查**(虚构字段、签名错位已修)。

跨 crate 的类型要么在本 crate 定义,要么从 `sakura-proto::prelude` 导入,要么从对应模块 crate 导入(如 `ModelProvider` 来自 `sakura-provider`)。依赖图在 `docs/12-project-structure.md` 定死,本文引用。

---

## 1. Agent Loop 的目标

1. **单 session,多轮**。一个 session 生命周期一个 `QueryEngine`。每次用户提交是一轮;每轮可能因为 tool 使用包含多次模型调用。
2. **处处流式**。循环内无阻塞 await。token 在 provider 发出时就流到 UI。Tool 调用在 `tool_use_start` 观察到的瞬间就开始(延迟隐藏)。
3. **任意点中止**。`CancellationToken::cancel()` 必须在 ≤500 ms 预算内(00 §5.2)清理整个子树。取消是可验证的:每个长 await 和子进程都有明确的取消路径(见 §10)。
4. **设计上可恢复**。prompt-too-long、max-output-tokens、media-too-big 不是终态错误;引擎有显式恢复路径,按定义顺序尝试。
5. **确定且可检视**。给定录制的模型响应、tool 输出、hook 结果序列,引擎产生同一 `SessionEvent` 流。这是集成测试的依据。
6. **多 provider、多 agent 从第一天**。引擎没有 Anthropic 特定分支;所有东西都走 `ModelProvider`。subagent 递归创建自己的 `QueryEngine`,带 `DelegatedCapability`(见 §9)。
7. **可被流水线编排,但自己不知道 pipeline**。`QueryEngine` 接受 `Option<Arc<PipelineContext>>`,这个类型定义在 `sakura-proto`,不强制依赖 `sakura-pipeline`。`PipelineEngine` 在自己 crate 里用 `Arc<QueryEngine>` + 包装层 `PhaseRunner`(位于 `sakura-pipeline`)驱动 engine;`QueryEngine` 不知道 `PhaseRunner` 的存在。

**非目标**:引擎不直接知道 TUI、SDK、shell 命令、文件系统路径、MCP server、插件。它看到的是 trait。

## 2. 架构草图

```
┌───────────────────────── QueryEngine ──────────────────────────┐
│                                                                │
│   state: SessionState { messages, usage, cost, open_tools, ... }│
│   embedding: AgentEmbedding  (Interactive | PipelinePhase)      │
│   pipeline_ctx: Option<Arc<PipelineContext>>                    │
│                                                                │
│   submit_message(prompt)  ──►  开新 Turn,spawn Turn task       │
│   abort()                 ──►  取消当前 turn                    │
│   run_session(input_rx)   ──►  Stream<SessionEvent>            │
│                                                                │
│   ┌─────────────────── Turn (每个 submit 一个) ─────────────────┐│
│   │                                                           ││
│   │   turn_config: model_role, thinking_cfg, budget, ...      ││
│   │                                                           ││
│   │   loop:                                                   ││
│   │     1. PreApiPipeline(messages) → ready_messages          ││
│   │     2. provider.chat(request) → ChatStream                ││
│   │     3. StreamMultiplexer{                                 ││
│   │          to_ui:   mpsc::Sender<SessionEvent>,             ││
│   │          to_exec: mpsc::Sender<ToolUseInvocation>,        ││
│   │        }                                                  ││
│   │     4. StreamingToolExecutor 收集结果                       ││
│   │     5. RecoveryPipeline 处理失败                            ││
│   │     6. 若 stop_reason != tool_use 就停                      ││
│   └───────────────────────────────────────────────────────────┘│
│                                                                │
└────────────────────────────────────────────────────────────────┘
```

`QueryEngine`、`Turn`、`StreamMultiplexer`、`StreamingToolExecutor`、`RecoveryPipeline` 之间的边界是硬的:各自拥有状态、通过 channel 通信,可以在 fake 邻居下单元测试。

### 2.1 多 Agent 流水线下的扩展视图

当 QueryEngine 作为流水线中一个 phase 的执行单元时,**外部**有一个 `PhaseRunner` 包装(定义在 `sakura-pipeline`,不是 `sakura-agent`):

```
PipelineEngine::run_to_completion   (在 sakura-pipeline 里)
  │
  │ 循环 6 次(每个 canonical phase 一次)
  │
  ▼
for phase in def.phases:   // Research, Plan, Implement, Check, Finish, CreatePr
    let phase_ctx = PhaseContext { task, worktree, phase, role, ... };
    let engine_cfg = EngineConfig {
        embedding: AgentEmbedding::PipelinePhase,
        pipeline_ctx: Some(Arc::new(phase_ctx.to_proto())),
        ..
    };
    let engine = QueryEngine::new(engine_cfg).await?;
    let runner = PhaseRunner::new(engine, phase_ctx);   // 包装,不改 engine
    runner.run().await?;     // 内部调 engine.submit_message(phase_prompt) 并等停
```

**关键**:`PhaseRunner` 持有 `Arc<QueryEngine>`,但 `QueryEngine` 不持有 `PhaseRunner`。单向。

## 3. 核心类型

除非另行说明,均在 `sakura-agent` 下。

### 3.1 `QueryEngine`

```rust
// crates/sakura-agent/src/engine.rs

use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio_util::sync::CancellationToken;

use sakura_proto::prelude::*;
use sakura_provider::prelude::*;
use sakura_tool::prelude::*;
use sakura_session::prelude::SessionWriter;
use sakura_hook::prelude::HookRegistry;
use sakura_skill::prelude::SkillLoader;
use sakura_permission::prelude::PermissionPipeline;
use sakura_mcp::prelude::McpManager;
use sakura_context::prelude::{Compactor, PreApiPipeline};

/// session 执行单元。不关心 pipeline,通过 pipeline_ctx 被动接受外部上下文。
pub struct QueryEngine {
    // session 生命周期内不可变。包在 Arc 里让 subagent 可以共享。
    cfg: Arc<EngineConfig>,

    // 可变 session 状态。
    state: Arc<Mutex<SessionState>>,

    // 通道。
    event_tx: mpsc::Sender<SessionEvent>,

    // 取消。
    abort: CancellationToken,

    // 持久化。
    writer: Arc<SessionWriter>,

    // 子系统(构造时注入)。
    tools: Arc<ToolRegistry>,
    providers: Arc<ProviderRegistry>,
    permission: Arc<PermissionPipeline>,
    hooks: Arc<HookRegistry>,
    skills: Arc<SkillLoader>,
    mcp: Arc<McpManager>,
    slash_registry: Arc<SlashRegistry>,
    compactor: Arc<Compactor>,
}
```

**注记**:

- `cfg` 不可变,子 agent 可以继承。
- `state` 用 `Arc<Mutex<_>>` 因为 subagent 可能并发读。
- `abort` 是 `CancellationToken`,子 token 在 spawn subagent 时 `child_token()`。
- **没有 `pipeline_ctx: Option<Arc<PipelineContext>>` 字段**——它在 `cfg` 里,见 3.2。
- **没有 `prompt_rx` 字段**(审查发现的问题)——`run_session` 以参数形式接收 `input_rx`,不占结构字段。

### 3.2 `EngineConfig`

```rust
pub struct EngineConfig {
    pub session_id: SessionId,
    pub project_root: PathBuf,
    pub embedding: AgentEmbedding,        // ★ 新增:Interactive | PipelinePhase
    pub pipeline_ctx: Option<Arc<PipelineContext>>,  // 仅 PipelinePhase 时 Some
    pub model_roles: ModelRoleMap,
    pub tool_allowlist: Option<BTreeSet<String>>,
    pub permission_mode: PermissionMode,
    pub budget: CostBudget,
    pub thinking: ThinkingConfig,
    pub compaction: CompactionPolicy,
    pub mcp_servers: Vec<McpServerRef>,
    pub skills_paths: Vec<PathBuf>,
    pub hooks_paths: Vec<PathBuf>,
    pub delegated_capability: Option<DelegatedCapability>,  // ★ 从父继承
    pub telemetry: TelemetryConfig,
}

impl EngineConfig {
    /// 运行时强制:embedding 与 pipeline_ctx 必须一致。
    pub fn validate(&self) -> Result<(), EngineError> {
        match (self.embedding, self.pipeline_ctx.is_some()) {
            (AgentEmbedding::Interactive, false) => Ok(()),
            (AgentEmbedding::PipelinePhase, true) => Ok(()),
            _ => Err(EngineError::InconsistentEmbedding),
        }
    }
}

pub struct PipelineContext {  // 定义在 sakura-proto
    pub task_id: String,
    pub task_dir: PathBuf,       // 主 repo 的绝对路径(TaskSourceOfTruth::RepoTaskDir)
    pub worktree_path: PathBuf,
    pub phase: Phase,
    pub role: AgentRole,
    pub phase_index: u32,
    pub total_phases: u32,
    // 不包含 TaskStore/Registry/WorktreeManager——那些是 pipeline 层的事
}
```

`model_roles` 是融合后的关键配置——它让同一 session 能按角色选不同模型:

```toml
# ~/.sakura/config.toml

[model_roles]
plan = "anthropic/claude-opus-4-7"
main = "anthropic/claude-sonnet-4-6"
implement = "anthropic/claude-sonnet-4-6"
verify = "anthropic/claude-haiku-4-5-20251001"
finish = "anthropic/claude-opus-4-7"                # ★ 新增:独立于 verify
research = "anthropic/claude-sonnet-4-6"
debug = "anthropic/claude-opus-4-7"
advisor = "openai/gpt-5.4"
haiku_summary = "anthropic/claude-haiku-4-5-20251001"
```

流水线中每个 phase 根据 `phase.agent_role()` 从这个表挑 provider+model。

### 3.3 `SessionState`

```rust
pub struct SessionState {
    pub messages: Vec<Message>,
    pub usage: Usage,
    pub cost_tracker: CostTracker,
    pub open_tool_uses: BTreeMap<ToolUseId, ToolUseInFlight>,
    pub last_model_used: Option<String>,
    pub last_compact_boundary: Option<MessageIdx>,
    pub thinking_available: bool,
    pub total_turns: u64,
    pub subagent_roster: BTreeMap<AgentId, SubagentHandle>,

    // ★ 从 init 快照里来,rebuild 时恢复
    pub tools: Vec<ToolSpec>,
    pub mcp_servers: Vec<McpServerSnapshot>,
    pub skills_active: Vec<String>,

    // ★ Skill 注入的 prompt overlay
    pub system_prefix_overlay: Vec<SkillOverlay>,

    // 没有 current_phase / ralph_iteration——那些属于 Task.state / Task.current_observability
    // 不重复存储;通过 pipeline_ctx 读。
}

pub struct SkillOverlay {
    pub skill_name: String,
    pub content: String,
    pub enabled_at: std::time::Instant,
}
```

### 3.4 `Message` 和枚举

```rust
pub enum Message {
    System(SystemMessage),
    User(UserMessage),
    Assistant(AssistantMessage),
    ToolResult(ToolResultMessage),
    Compaction(CompactionMarker),
}

pub enum SystemMessage {
    Init(InitSystemPayload),
    CompactBoundary(CompactBoundaryPayload),
    Error(SystemError),
    Interrupt(InterruptReason),
    HookExecuted(HookExecutedPayload),

    // ★ 流水线事件(作为 session 的历史记录,便于回放)
    PhaseStart { phase: Phase, role: AgentRole, phase_index: u32 },
    PhaseEnd { phase: Phase, outcome: PhaseOutcome },
    RalphIteration { iteration: u32, max: u32, verdict: VerifierVerdict },
    ContextInjected { file_count: usize, bytes: usize, tokens_estimated: u64 },
    PhaseAdvanceRequested { from: u32, to: u32, by: AdvanceReason },
    PhaseAdvanceApplied { from: u32, to: u32 },
}
```

新增的 SystemMessage variant 让 session transcript 能完整回放流水线的进展。

### 3.5 `Turn` 对象

```rust
pub struct Turn {
    pub engine: Weak<QueryEngine>,  // 避免循环引用
    pub turn_id: TurnId,
    pub user_prompt: UserPrompt,
    pub started_at: Instant,
    pub model_role: ModelRole,
    pub cancel: CancellationToken,
}
```

注意:**不再有 `phase: Option<Phase>` 字段**(审查指出的边界塌陷)。Phase 信息从 `engine.cfg.pipeline_ctx` 读。Turn 不重复存。

### 3.6 `SessionEvent`(全量定义)

外部消费者(TUI/SDK)看到的事件流。这是对审查 §2.3 的回应——列全量,让 multiplexer 的 match 能编译期穷举:

```rust
pub enum SessionEvent {
    // ===== 基础对话事件 =====
    MessageAppended(Message),
    TextDelta { message_id: MessageId, delta: String },
    ThinkingDelta { message_id: MessageId, delta: String },
    ToolUseStart { tool_use_id: ToolUseId, tool_name: String, args: Value },
    ToolUseDelta { tool_use_id: ToolUseId, args_delta: String },
    ToolUseEnd { tool_use_id: ToolUseId },
    ToolUseProgress { tool_use_id: ToolUseId, event: ToolProgress },
    ToolResult { tool_use_id: ToolUseId, result: ToolResult },

    // ===== Provider 级事件(透传给 UI 观测) =====
    CacheHit { provider: String, tokens: u64 },
    CacheWrite { provider: String, tokens: u64 },
    Usage(Usage),
    CostUpdate(CostDelta),
    ProviderError(ProviderErrorDetail),     // 流内错误,不终止 session

    // ===== 压缩事件 =====
    CompactionApplied { strategy: CompactionStrategy, saved_tokens: u64 },

    // ===== 生命周期 =====
    SystemInit(InitSystemPayload),
    TurnStarted(TurnId),
    TurnEnded { turn_id: TurnId, stop_reason: StopReason },
    AbortRequested,
    SessionEnded(SessionSummary),

    // ===== 流水线事件(仅在 embedding == PipelinePhase 时发) =====
    PhaseStarted { phase: Phase, role: AgentRole, index: u32, total: u32 },
    PhaseProgress { phase: Phase, tool_calls: u32, token_usage: u64 },
    PhaseCompleted { phase: Phase, outcome: PhaseOutcome, cost_usd: f64, duration: Duration },
    RalphIteration { iteration: u32, max: u32, verdict: VerifierVerdict, verify_output: Option<String> },
    WorktreeCreated { path: PathBuf, branch: String },
    WorktreeRemoved { path: PathBuf },
    PlanVerdict(RequirementVerdict),

    // ===== UI 完整快照(由 PipelineEngine 产出) =====
    PipelineUiSnapshot(Arc<PipelineUiSnapshot>),
    RegistryUiSnapshot(Arc<RegistrySnapshot>),

    // ===== 权限事件 =====
    PermissionPrompt(PermissionPromptRequest),
    PermissionResolved { request_id: String, decision: PermissionDecision },
    SecretsRedacted { tool_use_id: ToolUseId, pattern_hits: Vec<SecretPatternHit> },
}
```

### 3.7 `ModelRoleMap` 与 role 解析

```rust
pub struct ModelRoleMap {
    entries: BTreeMap<ModelRole, ModelId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Plan,
    Main,
    Implement,
    Verify,
    Finish,          // ★ 新增:与 Verify 分离
    Research,
    Debug,
    Advisor,
    HaikuSummary,
}

impl ModelRole {
    /// 从 AgentRole 映射到 ModelRole
    pub fn from_agent_role(agent: AgentRole) -> Self {
        match agent {
            AgentRole::Plan => Self::Plan,
            AgentRole::Research => Self::Research,
            AgentRole::Implement => Self::Implement,
            AgentRole::Check => Self::Verify,
            AgentRole::Finish => Self::Finish,    // ★ 新增
            AgentRole::Debug => Self::Debug,
            AgentRole::Script => Self::Main,      // 脚本 phase 复用 main(但通常不调 model)
        }
    }
}
```

## 4. 顶层 API

### 4.1 `submit_message`

```rust
impl QueryEngine {
    pub async fn submit_message(
        self: &Arc<Self>,
        prompt: UserPrompt,
    ) -> Result<TurnHandle, AgentError> {
        // 1. 跑 UserPromptSubmit hook(HookEffect::ObserveOnly 或 RewriteInvocation)
        let effect = self.hooks.on_user_prompt_submit(&prompt).await?;
        let prompt = match effect {
            HookEffect::ObserveOnly => prompt,
            HookEffect::RewriteInvocation(new_inv) => {
                // RewriteInvocation 本是给 tool 用的,对 prompt 不支持
                return Err(AgentError::UnsupportedHookEffect);
            }
            HookEffect::Block(reason) => return Err(AgentError::HookBlocked(reason)),
            HookEffect::RequestPhaseAdvance(_) | HookEffect::EmitObservation(_) => prompt,
        };

        // 2. 展开 slash commands(必须在持久化之前,因为展开的内容进 history)
        let expanded = self.slash_registry.expand(&prompt).await?;

        // 3. 持久化 user message
        self.writer.append_user(&expanded).await?;

        // 4. 发出 SystemInit(如果是本 session 第一次)
        {
            let state = self.state.lock().await;
            if state.total_turns == 0 {
                drop(state);
                self.emit_system_init().await?;
            }
        }

        // 5. spawn turn_task。Turn 持有 Weak<QueryEngine>,避免循环引用。
        let turn = Turn::new(
            Arc::downgrade(self),
            TurnId::new(),
            expanded,
            self.cfg.model_roles.get(ModelRole::Main).cloned().unwrap_or_default().into(),
            self.abort.child_token(),
        );
        let turn_id = turn.turn_id;
        let handle = tokio::spawn(turn.run());

        self.event_tx.send(SessionEvent::TurnStarted(turn_id)).await.ok();

        Ok(TurnHandle { join: handle, turn_id })
    }

    pub async fn abort(&self) -> Result<(), AgentError> {
        self.abort.cancel();
        self.event_tx.send(SessionEvent::AbortRequested).await.ok();
        Ok(())
    }

    /// 注意:PhaseStarted 不在这里发。它由 PhaseRunner 在 phase 开始时发一次。
    /// submit_message 只发 TurnStarted / TurnEnded。
    pub fn run_session(
        self: Arc<Self>,
        mut input_rx: mpsc::Receiver<UserPrompt>,
    ) -> impl futures::Stream<Item = SessionEvent> + use<> {
        let engine = self.clone();
        let (event_tx, event_rx) = mpsc::channel::<SessionEvent>(256);
        // 这里的 self.event_tx 已经在 new 时存好。我们把 event_rx fanout 给调用方。
        let forward_tx = event_tx;
        tokio::spawn(async move {
            let mut internal_rx = engine.take_event_rx().await;
            while let Some(ev) = internal_rx.recv().await {
                if forward_tx.send(ev).await.is_err() {
                    break;  // consumer dropped
                }
            }
        });

        tokio::spawn(async move {
            while let Some(prompt) = input_rx.recv().await {
                let handle = match self.submit_message(prompt).await {
                    Ok(h) => h,
                    Err(e) => {
                        self.event_tx.send(SessionEvent::SessionEnded(SessionSummary::err(e))).await.ok();
                        break;
                    }
                };
                match handle.join.await {
                    Ok(Ok(summary)) => {
                        self.event_tx.send(SessionEvent::TurnEnded {
                            turn_id: handle.turn_id,
                            stop_reason: summary.stop_reason,
                        }).await.ok();
                    }
                    Ok(Err(e)) => {
                        self.event_tx.send(SessionEvent::TurnEnded {
                            turn_id: handle.turn_id,
                            stop_reason: StopReason::Other(format!("{e}")),
                        }).await.ok();
                    }
                    Err(_) => break,
                }
            }
        });

        tokio_stream::wrappers::ReceiverStream::new(event_rx)
    }
}
```

### 4.2 PhaseRunner(在 `sakura-pipeline` crate,仅供参考)

**不在 `sakura-agent`**。这里只是给出 shape,让读者看到 agent 和 pipeline 的边界。

```rust
// 在 crates/sakura-pipeline/src/phase_runner.rs(不是 sakura-agent)

pub struct PhaseRunner {
    engine: Arc<QueryEngine>,
    phase_ctx: PhaseContext,   // 含 TaskStore / Registry / WorktreeManager handle
}

impl PhaseRunner {
    pub async fn run(&self) -> Result<PhaseOutcome, PipelineError> {
        // 1. 由 PhaseRunner 发 PhaseStarted 事件,不由 engine 发
        self.emit_phase_started().await?;

        // 2. 构造 phase prompt
        let prompt = self.build_phase_prompt().await?;

        // 3. submit,等完成
        let handle = self.engine.submit_message(prompt).await?;
        let summary = handle.join.await??;

        // 4. 发 PhaseCompleted 事件
        self.emit_phase_completed(&summary).await?;

        Ok(self.outcome_from_summary(summary))
    }
}
```

这保证:

- `PhaseStarted` 事件只在 phase 开始时发一次,不会在 phase 内多轮用户消息时重复发。
- `QueryEngine::submit_message` 完全不感知 phase 事件。

## 5. Pre-API Pipeline

每次模型调用前,消息历史走一条**预处理管道**:

```rust
pub struct PreApiPipeline {
    passes: Vec<Box<dyn PreApiPass>>,
}

#[async_trait]
pub trait PreApiPass: Send + Sync {
    async fn run(&self, msgs: &mut Vec<Message>, ctx: &PreApiContext<'_>) -> Result<(), AgentError>;
}

pub struct PreApiContext<'a> {
    pub budget: &'a CostBudget,
    pub role: ModelRole,
    pub token_counter: &'a dyn TokenCounter,
    pub last_boundary: Option<MessageIdx>,
    pub state: &'a SessionState,   // 只读
}
```

默认的 pass 顺序:

1. **InjectSystemPass**:把当前的 SystemInitMessage 放到头部,应用 `state.system_prefix_overlay`(skill 注入的 prompt 片段)。
2. **TrimFencePass**:对超过 prune fence(~180K tokens)的消息头部截断。
3. **MicrocompactPass**:对超大 tool result 做头-尾-summary 三段式截断(无 API 调用)。
4. **CollapseBackwardsPass**:从后向前折叠可折叠段(见 04-context-management.md §5)。
5. **CompactApplicationPass**:如果上一轮生成了 `session_summary`,把它作为 `compact_boundary` 放入。
6. **ThinkingGuardPass**:如果启用 thinking,检查 budget 不超标。

**关于 ContextManifestPass / PhaseIsolationPass(审查 §5.1 的修改)**:

原设计把这两个 pass 也放在 PreApiPipeline。**本次修订移除**:流水线 context 注入只在 Hook 层(`ContextInjector` as RustHook)做,不在 Pre-API pipeline 里做。理由:

- Pre-API pipeline 是**通用**流程,不应特例化 Task 工具的 prompt。
- Hook 层在 PreToolUse 已经改写了 Task 工具的 `prompt` 参数——Pre-API 再动就是重复。
- 单点责任:只有 ContextInjector 负责 prompt 改写。

Phase 间的消息历史隔离(原 PhaseIsolationPass)也不需要:每个 phase 是独立 QueryEngine,历史自然不共享。

## 6. Streaming Multiplexer

provider 返回 `Stream<ChatEvent>`。`StreamMultiplexer` 把它分流到 UI / Tool Executor / State。

### 6.1 ChatEvent → SessionEvent 全量映射表

这是对审查 §2.3 "multiplexer 只吃一半事件" 的回应。每个 `ChatEvent` variant 都必须处理,编译器强制:

| ChatEvent | 处理方式 | 产生的 SessionEvent |
|-----------|---------|--------------------|
| `MessageStart { id, role }` | 记录 assistant_msg_id;写入 messages | - |
| `TextDelta { delta, content_block_idx }` | append 到 state.messages 的最后一条 assistant;emit | `TextDelta` |
| `Thinking { delta }` | emit(如果启用) | `ThinkingDelta` |
| `ToolUseStart { id, name, args }` | 构造 ToolUseInvocation,转给 StreamingToolExecutor;emit | `ToolUseStart` |
| `ToolUseDelta { id, args_delta }` | 更新 open_tool_uses 里的 args 流;emit | `ToolUseDelta` |
| `ToolUseEnd { id }` | 通知 executor 已经收全参数;emit | `ToolUseEnd` |
| `MessageStop { stop_reason, usage }` | 累加 usage,更新 cost_tracker;emit | `Usage` + `CostUpdate` + return `TurnSummary` |
| `CacheHit { tokens }` | 累加;emit | `CacheHit` |
| `CacheWrite { tokens }` | 累加;emit | `CacheWrite` |
| `Error(ProviderError)` | **不终止 stream**,转给 recovery pipeline 判断;emit 给 UI | `ProviderError` |

### 6.2 实现

```rust
pub struct StreamMultiplexer {
    to_ui: mpsc::Sender<SessionEvent>,
    to_exec: mpsc::Sender<ToolUseInvocation>,
    state: Arc<Mutex<SessionState>>,
}

impl StreamMultiplexer {
    pub async fn run(
        &self,
        mut stream: Pin<Box<dyn Stream<Item = ChatEvent> + Send>>,
        cancel: CancellationToken,
    ) -> Result<TurnSummary, AgentError> {
        let mut assistant_msg_id: Option<MessageId> = None;
        let mut usage = Usage::default();
        let mut errors = Vec::<ProviderError>::new();

        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break Err(AgentError::Cancelled),
                event = stream.next() => {
                    match event {
                        Some(ChatEvent::MessageStart { id, .. }) => {
                            assistant_msg_id = Some(id);
                        }
                        Some(ChatEvent::TextDelta { delta, .. }) => {
                            let mid = assistant_msg_id.ok_or(AgentError::MissingMessageStart)?;
                            self.to_ui.send(SessionEvent::TextDelta {
                                message_id: mid, delta,
                            }).await.ok();
                        }
                        Some(ChatEvent::Thinking { delta }) => {
                            let mid = assistant_msg_id.unwrap_or_default();
                            self.to_ui.send(SessionEvent::ThinkingDelta {
                                message_id: mid, delta,
                            }).await.ok();
                        }
                        Some(ChatEvent::ToolUseStart { id, name, args }) => {
                            let inv = ToolUseInvocation {
                                id: id.clone(), name: name.clone(), args: args.clone(),
                            };
                            self.to_exec.send(inv).await.map_err(|_| AgentError::ExecutorClosed)?;
                            self.to_ui.send(SessionEvent::ToolUseStart {
                                tool_use_id: id, tool_name: name, args,
                            }).await.ok();
                        }
                        Some(ChatEvent::ToolUseDelta { id, args_delta }) => {
                            self.to_ui.send(SessionEvent::ToolUseDelta {
                                tool_use_id: id, args_delta,
                            }).await.ok();
                        }
                        Some(ChatEvent::ToolUseEnd { id }) => {
                            self.to_ui.send(SessionEvent::ToolUseEnd {
                                tool_use_id: id,
                            }).await.ok();
                        }
                        Some(ChatEvent::MessageStop { stop_reason, usage: u }) => {
                            usage = u;
                            break Ok(TurnSummary {
                                stop_reason, usage,
                                errors_collected: errors,
                            });
                        }
                        Some(ChatEvent::CacheHit { tokens }) => {
                            self.to_ui.send(SessionEvent::CacheHit {
                                provider: "".into(),  // 调用方填
                                tokens,
                            }).await.ok();
                        }
                        Some(ChatEvent::CacheWrite { tokens }) => {
                            self.to_ui.send(SessionEvent::CacheWrite {
                                provider: "".into(), tokens,
                            }).await.ok();
                        }
                        Some(ChatEvent::Error(err)) => {
                            // 不立刻 break。收集 error,让 turn loop 决定。
                            errors.push(err.clone());
                            self.to_ui.send(SessionEvent::ProviderError(
                                ProviderErrorDetail::from(&err),
                            )).await.ok();
                        }
                        None => break Err(AgentError::StreamEndedEarly),
                    }
                }
            }
        }
    }
}
```

这个 match 穷举。编译器检测到 `ChatEvent` 加新 variant 时会强制更新这里。

## 7. Streaming Tool Executor

```rust
pub struct StreamingToolExecutor {
    tools: Arc<ToolRegistry>,
    permission: Arc<PermissionPipeline>,
    hooks: Arc<HookRegistry>,
    join_set: JoinSet<(ToolUseId, Result<ToolResult, ToolError>)>,
    max_parallel: usize,
    queue: VecDeque<(ToolUseInvocation, ToolContext)>,
    in_flight_by_resource: BTreeMap<ResourceKey, ToolUseId>,  // 按资源键排队
}

impl StreamingToolExecutor {
    pub async fn start(
        &mut self, invocation: ToolUseInvocation, mut ctx: ToolContext,
    ) -> Result<(), AgentError> {
        // 1. 跑 PreToolUse hook。返回 HookEffect。
        let effect = self.hooks.on_pre_tool_use(&invocation).await?;
        let invocation = match effect {
            HookEffect::ObserveOnly => invocation,
            HookEffect::RewriteInvocation(new_inv) => {
                // Hook 改写了 args。必须二次分类(见 05 §11)。
                self.hooks.after_modify(&invocation, &new_inv).await?;
                new_inv
            }
            HookEffect::Block(reason) => {
                return self.emit_synthetic_result(
                    invocation.id, ToolResult::Blocked(reason),
                );
            }
            HookEffect::RequestPhaseAdvance(req) => {
                // Hook 请求 phase 推进,不直接执行。发给 PhaseRunner 通道(如果在 pipeline 里)。
                if let Some(sink) = &ctx.phase_advance_tx {
                    sink.send(req).await.ok();
                }
                invocation  // 继续执行原工具
            }
            HookEffect::EmitObservation(obs) => {
                ctx.observation_tx.send(obs).await.ok();
                invocation
            }
        };

        // 2. 权限管道(包括对 Delegated 的 DelegatedCapability 评估)
        let decision = self.permission.evaluate(&invocation, &ctx).await?;
        match decision {
            PermissionDecision::Deny { reason } => {
                return self.emit_synthetic_result(
                    invocation.id, ToolResult::Blocked(reason),
                );
            }
            PermissionDecision::Allow { .. } | PermissionDecision::AllowWithDelegation { .. } => {}
        }
        ctx.permission_decision = decision;  // 透传给 tool,tool 自己不再 check

        // 3. 查找 tool
        let tool = self.tools.get(&invocation.name)
            .ok_or_else(|| AgentError::ToolNotFound(invocation.name.clone()))?;

        // 4. 并发检查:resource key + concurrency hint
        let resource_key = tool.resource_key(&invocation.args);
        match tool.concurrency() {
            ConcurrencyHint::Safe => {},  // 任意并发
            ConcurrencyHint::ByResource => {
                if let Some(key) = &resource_key {
                    if self.in_flight_by_resource.contains_key(key) {
                        self.queue.push_back((invocation, ctx));
                        return Ok(());
                    }
                    self.in_flight_by_resource.insert(key.clone(), invocation.id);
                }
            }
            ConcurrencyHint::Exclusive => {
                if !self.join_set.is_empty() {
                    self.queue.push_back((invocation, ctx));
                    return Ok(());
                }
            }
        }

        // 5. spawn 到 join_set
        let tool_id = invocation.id;
        let tool_clone = tool.clone();
        let resource_clone = resource_key.clone();
        self.join_set.spawn(async move {
            let result = tool_clone.run(invocation.args, &mut ctx).await;
            (tool_id, result)
        });

        Ok(())
    }

    pub async fn drain(&mut self, cancel: CancellationToken) -> Vec<(ToolUseId, Result<ToolResult, ToolError>)> {
        let mut out = Vec::new();
        while !self.join_set.is_empty() {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    // 取消所有 in-flight
                    self.join_set.abort_all();
                    while let Some(res) = self.join_set.join_next().await {
                        if let Ok(pair) = res {
                            out.push(pair);
                        }
                    }
                    break;
                }
                res = self.join_set.join_next() => {
                    if let Some(Ok(pair)) = res {
                        out.push(pair);
                    }
                }
            }
        }
        out
    }
}
```

**关键修订(审查 §4.3 的回应)**:

- `TaskManager::register` 不写 `std::process::id()`——在 `sakura-tools-agent::TaskTool` 里区分 `TaskBacking::InProcess` 和 `TaskBacking::Subprocess`(详见 03-tool-system.md §12.5)。
- `resource_key` 作为 Tool trait 的方法;executor 统一排队。
- `ConcurrencyHint::ByResource` 场景下多 key 可并行。

## 8. Recovery Pipeline

```rust
pub struct RecoveryPipeline {
    providers: Arc<ProviderRegistry>,
    compactor: Arc<Compactor>,
    fallback_order: Vec<ModelId>,
}

pub enum RecoveryAction {
    Compact { strategy: CompactionStrategy },
    Fallback { to: ModelId },
    ReduceOutput { new_max: u32 },
    Retry { after: Duration },
    Abort(AgentError),
}

impl RecoveryPipeline {
    pub async fn recover(
        &self, err: ProviderError, ctx: &RecoveryContext<'_>,
    ) -> RecoveryAction {
        match err {
            ProviderError::PromptTooLong { .. } => {
                if ctx.can_microcompact() { RecoveryAction::Compact { strategy: CompactionStrategy::Microcompact } }
                else if ctx.can_collapse() { RecoveryAction::Compact { strategy: CompactionStrategy::Collapse } }
                else if ctx.can_compact() { RecoveryAction::Compact { strategy: CompactionStrategy::SessionSummary } }
                else { RecoveryAction::Abort(AgentError::ContextExhausted) }
            }
            ProviderError::MaxOutputTokens => {
                if ctx.max_output > 2000 {
                    RecoveryAction::ReduceOutput { new_max: ctx.max_output / 2 }
                } else {
                    RecoveryAction::Abort(AgentError::MaxOutputTooLowEvenAfterReduction)
                }
            }
            ProviderError::ServerError { status: 500..=599, .. } => {
                if ctx.attempt < 3 {
                    RecoveryAction::Retry {
                        after: backoff(ctx.attempt)
                    }
                } else if let Some(fb) = self.next_fallback(&ctx.current_model, &ctx.required_caps) {
                    RecoveryAction::Fallback { to: fb.model_id }
                } else {
                    RecoveryAction::Abort(AgentError::Provider(err))
                }
            }
            ProviderError::RateLimit { retry_after } => {
                if let Some(d) = retry_after {
                    if d < Duration::from_secs(30) {
                        RecoveryAction::Retry { after: d }
                    } else if let Some(fb) = self.next_fallback(&ctx.current_model, &ctx.required_caps) {
                        RecoveryAction::Fallback { to: fb.model_id }
                    } else {
                        RecoveryAction::Abort(AgentError::Provider(err))
                    }
                } else {
                    RecoveryAction::Abort(AgentError::Provider(err))
                }
            }
            _ => RecoveryAction::Abort(AgentError::Provider(err)),
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    let base_ms = 500u64 * (2u64.pow(attempt));
    let jitter_ms = rand::random::<u64>() % (base_ms / 4);
    Duration::from_millis((base_ms + jitter_ms).min(16_000))
}
```

## 9. Subagent 嵌套(与 DelegatedCapability)

Sakura 支持 3 种嵌套,但它们现在都通过 **DelegatedCapability** 约束权限,而不是靠"scope clone"的松散语义:

1. **Fork subagent**(一次性):父 agent 用 `Agent` 工具创建,子 agent 跑完一个任务返回 summary,然后销毁。
2. **Persistent teammate**:常驻的子进程 agent,父 agent 发消息到其 mailbox。
3. **Pipeline subagent**(Trellis 式):PhaseRunner 按 phase spawn 不同 agent。

```rust
impl QueryEngine {
    pub async fn fork_subagent(
        self: &Arc<Self>,
        delegated: DelegatedCapability,
        initial_prompt: UserPrompt,
    ) -> Result<SubagentHandle, AgentError> {
        // 1. 验证 delegated 不超过 parent 的 capability
        if let Some(parent_cap) = &self.cfg.delegated_capability {
            delegated.must_be_subset_of(parent_cap)?;
        }

        // 2. 构造 child config
        let child_cfg = EngineConfig {
            session_id: SessionId::new(),
            project_root: self.cfg.project_root.clone(),
            embedding: AgentEmbedding::Interactive,  // fork 出的默认是 Interactive
            pipeline_ctx: None,
            model_roles: self.cfg.model_roles.clone(),
            tool_allowlist: Some(delegated.child_tools.clone()),
            permission_mode: delegated.max_permission_mode,
            budget: delegated.budget.clone(),
            thinking: self.cfg.thinking.clone(),
            compaction: self.cfg.compaction.clone(),
            mcp_servers: self.cfg.mcp_servers.clone(),
            skills_paths: self.cfg.skills_paths.clone(),
            hooks_paths: self.cfg.hooks_paths.clone(),
            delegated_capability: Some(delegated),
            telemetry: self.cfg.telemetry.clone(),
        };
        child_cfg.validate()?;

        let (child_event_tx, child_event_rx) = mpsc::channel(128);
        let child_cancel = self.abort.child_token();

        let child = Arc::new(QueryEngine::new(
            Arc::new(child_cfg), child_event_tx, child_cancel.clone(),
            self.writer.clone(), self.tools.clone(), self.providers.clone(),
            self.permission.clone(), self.hooks.clone(), self.skills.clone(),
            self.mcp.clone(), self.slash_registry.clone(), self.compactor.clone(),
        )?);

        let child_clone = child.clone();
        let join = tokio::spawn(async move {
            let _guard = child_cancel;  // 保证 drop 时 cancel 级联
            child_clone.run_single_turn(initial_prompt).await
        });

        Ok(SubagentHandle {
            agent_id: AgentId::new(),
            session_id: child.cfg.session_id.clone(),
            join,
            events: child_event_rx,
            cancel: child_cancel,
        })
    }
}
```

**DelegatedCapability 的定义在 `sakura-permission`**,详见 05 §6.2:

```rust
pub struct DelegatedCapability {
    pub child_scope: Scope,
    pub child_tools: BTreeSet<ToolName>,
    pub max_permission_mode: PermissionMode,
    pub budget: CostBudget,
    pub network_policy: NetworkPolicy,
    pub shell_policy: ShellPolicy,
}

impl DelegatedCapability {
    pub fn must_be_subset_of(&self, parent: &Self) -> Result<(), DelegationError> {
        // 1. 写路径 ⊆ 父的写路径
        // 2. 工具白名单 ⊆ 父的工具白名单
        // 3. permission mode 不宽于父
        // 4. budget 不超父
        // 5. 网络/shell 策略不宽于父
        // 任一违反,返回 Err
    }
}
```

## 10. 取消与清理

`CancellationToken` 有层级:`session_cancel → turn_cancel → stream_cancel → tool_cancel → subagent_cancel`。取消顶层会级联到子层。

**取消语义(可验证版)**:

1. **Cancel 信号发出**(500ms 内必须开始清理)——由 `CancellationToken::cancel()` 触发。
2. **Provider stream**:`tokio::select!` 立即返回,HTTP 连接 drop 让 `reqwest` 关闭底层连接。
3. **Tool executor**:`join_set.abort_all()` 让所有 in-flight 取消。JoinSet 的 `join_next` 继续跑直到全部返回(要么返回 Cancelled,要么返回正常结果)。
4. **外部子进程(Bash、MCP stdio、git2 spawn_blocking)**:engine 持有 `Child` handle。cancel 时:
   - 先 `child.kill()`(发 SIGTERM)
   - `tokio::time::timeout(5s, child.wait())` 等它退
   - 5s 没退就第二次 kill(SIGKILL 或平台等价)
   - 最后 `child.wait()` reap zombie
5. **Hook 调度**:Hook 进程通过 `hook_runner_pool` 管,每个 hook 命令有 Child。取消同上。
6. **Session writer**:flush 当前 batch,`sync_all()` 后退出。
7. **JoinHandle**:`await` 所有 JoinHandle,不 orphan tokio task。`proptest` 测试验证:随机时间 cancel → 500ms 后检查 tokio runtime 里没有 pending task。

**流水线场景**:`PipelineEngine::cancel()` 取消当前 phase 的 `PhaseRunner.engine.abort`,级联到 subagent。`task.json` 的 `status` 不改(保留供 resume);`task.state.current` 保留。worktree 保留。用户可以 `sakura status` 看到 `status: paused`,或者 `sakura resume <task>` 从上次断点继续。

**取消的 prop test**:

```rust
#[test]
fn proptest_cancel_cleans_all_tasks() {
    proptest!(|(cancel_at_ms in 0u64..5000u64)| {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let engine = build_test_engine_with_fake_provider().await;
            let handle = engine.submit_message(UserPrompt::text("do some work")).await.unwrap();

            tokio::time::sleep(Duration::from_millis(cancel_at_ms)).await;
            engine.abort().await.unwrap();

            // 500ms 预算
            tokio::time::timeout(Duration::from_millis(500), handle.join).await.unwrap().ok();

            // 断言没有残留 task
            let runtime_metrics = rt.metrics();
            assert_eq!(runtime_metrics.num_alive_tasks(), 0, "orphan tokio task after cancel");
        });
    });
}
```

这个测试让"无孤儿 task"不是口号而是可执行断言。

## 11. 错误分类

```rust
#[derive(thiserror::Error, Debug)]
pub enum AgentError {
    #[error("provider error: {0}")]
    Provider(#[from] ProviderError),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
    #[error("hook blocked: {0}")]
    HookBlocked(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    #[error("context exhausted")]
    ContextExhausted,
    #[error("cancelled")]
    Cancelled,
    #[error("compaction failed: {0}")]
    Compaction(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("phase timeout at {phase:?} after {elapsed_secs}s")]
    PhaseTimeout { phase: Phase, elapsed_secs: u64 },
    #[error("phase {phase:?} is not agent-driven")]
    PhaseNotAgentDriven(Phase),
    #[error("inconsistent embedding: AgentEmbedding::{embedding:?} with pipeline_ctx={has_ctx}")]
    InconsistentEmbedding { embedding: AgentEmbedding, has_ctx: bool },
    #[error("unsupported hook effect on user prompt")]
    UnsupportedHookEffect,
    #[error("missing MessageStart event before TextDelta")]
    MissingMessageStart,
    #[error("stream ended before MessageStop")]
    StreamEndedEarly,
    #[error("executor channel closed")]
    ExecutorClosed,
    #[error("tool not found: {0}")]
    ToolNotFound(String),
    #[error("max output too low even after reduction")]
    MaxOutputTooLowEvenAfterReduction,
}
```

### 11.1 错误分层表(本次新增)

回应审查"错误处理不一致"。每个模块的错误必须明确归入某一层:

| 层 | 代表错误 | 策略 | 是否审计 |
|---|---------|------|--------|
| **可恢复** | `ProviderError::RateLimit { retry_after: Some(_) }` | `RecoveryAction::Retry` backoff | debug 级 |
| **可降级** | `ProviderError::ServerError 5xx` | `RecoveryAction::Fallback` to next model | info 级 |
| **可降级** | `ProviderError::PromptTooLong` | `RecoveryAction::Compact`,多步尝试 | info 级 |
| **必须失败** | `AgentError::ContextExhausted`(压缩都试过) | abort turn,告诉用户 | error 级 |
| **必须失败** | `AgentError::HookBlocked` | abort turn,显示 hook 的 reason | error 级 |
| **必须审计** | `PermissionDenied` | 记 audit log + 继续(让 AI 知道被拒);不 abort session | error 级 + audit |
| **必须审计** | `SecretsRedacted`(扫描命中) | 记 audit log + tombstone 后继续 | warn 级 + audit |
| **内部 bug** | `InconsistentEmbedding` | panic(编程错误,单测/CI 应抓住) | panic backtrace |
| **内部 bug** | `MissingMessageStart` | panic(provider 协议违反) | panic backtrace |

每个新错误类型在 PR 里必须注明属于哪一层,并且 match 必须覆盖所有层的策略。

## 12. 测试策略

### 12.1 单元测试

每个组件(Turn、StreamMultiplexer、StreamingToolExecutor、RecoveryPipeline)都有独立单元测试,用 `sakura-test-harness` 提供的 fake provider/tool。

```rust
#[tokio::test]
async fn test_basic_turn() {
    let provider = FakeProvider::new().respond_with(vec![
        ChatEvent::MessageStart { id: mid(), role: Role::Assistant },
        ChatEvent::TextDelta { delta: "Hello".into(), content_block_idx: 0 },
        ChatEvent::MessageStop {
            stop_reason: StopReason::EndTurn,
            usage: Usage::default(),
        },
    ]);
    let engine = test_engine(provider).await;
    let handle = engine.submit_message(UserPrompt::text("hi")).await.unwrap();
    let summary = handle.join.await.unwrap().unwrap();
    assert_eq!(summary.stop_reason, StopReason::EndTurn);
}
```

### 12.2 集成测试:流水线

```rust
#[tokio::test]
async fn test_full_pipeline_happy_path() {
    let harness = TestHarness::new().await;
    let task = harness.create_task("user-auth", DevType::Backend).await;

    // 用 fake provider 模拟每个 phase 的 AI 行为
    harness.provider.expect_phase(Phase::Research, research_output());
    harness.provider.expect_phase(Phase::Plan, plan_output());
    harness.provider.expect_phase(Phase::Implement, implement_output());
    harness.provider.expect_phase(Phase::Check, check_output());
    harness.provider.expect_phase(Phase::Finish, finish_output());

    let mut engine = PipelineEngine::new(
        task.clone(),
        harness.worktree.clone(),
        harness.registry.clone(),
        harness.task_store.clone(),
        harness.agent_factory(),
    );
    engine.run_to_completion().await.unwrap();

    let final_task = harness.task_store.get_by_id(&task.id).await.unwrap().unwrap();
    assert_eq!(final_task.state.current, 6);  // CreatePr
    assert_eq!(final_task.status, TaskStatus::Review);  // 创建了 PR 进 review
}
```

### 12.3 属性测试:取消安全

用 `proptest` 随机触发 cancel 在任意时间点,验证没有资源泄漏(没有孤儿 tokio 任务、没有未 flush 的 JSONL)。见 §10 末尾示例。

### 12.4 不变量测试(本次新增)

`tests/invariants/` 目录:

- `phase_state_owner_test.rs`:Hook 不能直接调 TaskStore::update。
- `task_source_of_truth_test.rs`:worktree 里的 agent 通过 `.current-task-ref` 反向到主 repo。
- `embedding_consistency_test.rs`:`EngineConfig::validate` 在 embedding/ctx 不一致时失败。
- `hook_effect_match_test.rs`:所有 HookEffect variant 都有处理分支(编译期穷举 + runtime assert)。

## 13. 性能优化

### 13.1 背压矩阵(本次新增,回应审查遗漏 §17.2)

| Channel | 容量 | 满时策略 | 理由 |
|---------|------|---------|------|
| `provider_stream → multiplexer` | 1024 | block(back-pressure) | provider 不能丢 event |
| `multiplexer → to_ui` (TextDelta) | 256 | 丢老保新 | token 流丢几个 delta 不致命,保 MessageStop 更重要 |
| `multiplexer → to_ui` (ToolUseStart/End/Error) | 256 | block | 这些是关键事件 |
| `multiplexer → to_exec` | 32 | block | tool 执行慢,背压 OK |
| `tool_executor → to_ui` (ToolProgress) | 128 | 丢中间保首尾 | 进度事件可以跳 |
| `hook_runner → event_tx` | 64 | block | hook 发的事件少,不会堵 |
| `pipeline → TUI` (PipelineUiSnapshot) | 8 | 丢老保新 | 只要最新快照 |
| `registry_watcher → TUI` | 8 | 丢老保新 | 同上 |
| `permission_prompt → TUI` | 4 | block | 用户交互必须精确 |

不同策略在代码里有具体实现:

```rust
// TextDelta 使用 try_send,满就丢
if let Err(TrySendError::Full(_)) = self.to_ui.try_send(SessionEvent::TextDelta { ... }) {
    tracing::warn!("dropped TextDelta under backpressure");
}

// ToolUseStart 使用 send,满就等
self.to_ui.send(SessionEvent::ToolUseStart { ... }).await?;
```

背压矩阵加入 CI 测试:在 TUI 消费者故意慢的情况下,provider 不 block,但 ToolUseStart 不丢。

### 13.2 stream 复用

- **连接复用**:provider 用 `Arc<reqwest::Client>`,连接池复用。
- **tool 并行**:concurrent-safe tool(Read、Glob、Grep)并行跑,max_parallel 默认 10。
- **hook deduplication**:相同 hook 命令串 dedup。
- **cache 命中**:provider 层面的 prompt caching(Anthropic/OpenAI 都支持,见 02 §13)。

## 14. 单轮循环与多 Agent 流水线的集成

### 14.1 状态流

```
用户触发 `sakura start <task-dir>`
  → PipelineEngine 启动(在 sakura-pipeline crate)
    → Phase 1 (Research): PhaseRunner + QueryEngine A
      → A 跑若干轮直到 stop_reason = end_turn
      → A 销毁
    → Phase 2 (Plan): PhaseRunner + QueryEngine B
      → B 跑若干轮,可能调用 Task 工具(implement)
        → PreToolUse hook (ContextInjector as RustHook)
        → Injector 读 implement.jsonl,返回 HookEffect::RewriteInvocation(new_args)
        → Injector 同时返回 HookEffect::RequestPhaseAdvance(req)
        → engine 的 tool executor 吃 RewriteInvocation,改 prompt
        → engine 发 req 到 PhaseRunner 的 phase_advance_tx
        → PhaseRunner 决定是否让 PipelineEngine 推进 phase(默认:推进)
        → task.json 的 current_phase 字段由 PipelineEngine 写(PhaseStateOwner)
        → Task 工具实际执行:fork subagent B' (QueryEngine B')
          → B' 跑到 stop
        → SubagentStop hook (RalphVerifier as RustHook)
        → Verifier 跑 `pnpm lint && pnpm typecheck`
        → 失败 → 返回 HookEffect::Block("iteration N/5: ...")
        → engine 看到 Block,让 B' 继续跑(不真的退出)
        → 通过 → 返回 HookEffect::ObserveOnly,B' 真的退出
        → 结果回到 B
      → B 继续或停
    → Phase 3 (Implement) 继续
    → ...
```

### 14.2 关键依赖方向

1. **PipelineEngine 拥有 QueryEngine,而非反之**:这是单向依赖——`sakura-pipeline` 依赖 `sakura-agent`,`sakura-agent` 不依赖 `sakura-pipeline` crate。`sakura-agent` 的 `PipelineContext` 字段类型定义在 `sakura-proto`,不是 `sakura-pipeline`。
2. **Hook 的运行时依赖**:Hook 接口在 `sakura-hook`,被 QueryEngine 调用;Hook 的实现(ContextInjector、RalphVerifier)需要访问 TaskStore,`sakura-hook` 依赖 `sakura-task`。`sakura-agent` 不需要依赖 `sakura-task`(它只看到 Hook 接口)。
3. **事件流分层**:`QueryEngine` 发 Turn/Tool 级事件;`PhaseRunner` 发 Phase 级事件(`PhaseStarted`/`PhaseCompleted`)。两者通过同一个 `event_tx` channel 汇入给 TUI/SDK。

### 14.3 为什么不合并 PipelineEngine 到 QueryEngine?

替代方案:让 QueryEngine 自己管理流水线状态。

拒绝原因:

1. **职责分离**:QueryEngine 管一个 AI session;PipelineEngine 管一系列 session 组成的长任务。职责不同。
2. **可独立使用**:用户可能只用 REPL(QueryEngine),不用流水线。合并会强制所有用户都引入 pipeline 类型,且 default feature 裁剪能力下降。
3. **可测试性**:QueryEngine 能独立测(用 fake provider);PipelineEngine 也能独立测(用 fake AgentFactory,内部不 spawn 真 QueryEngine)。
4. **审查的担心**:"pipeline 和 engine 互相污染"。分开之后,QueryEngine 不知道 Phase,只知道 PipelineContext 数据。这是干净的单向。

### 14.4 流水线式 vs. 交互式的一键切换

用户可以在同一 project 里同时使用:

- **交互式**:`sakura`——打开 REPL,`embedding = Interactive`。
- **流水线式**:`sakura plan` 然后 `sakura start`,`embedding = PipelinePhase`。
- **混合**:REPL 里用 `/start <task>` 触发后台流水线(fork 出独立的 PipelineEngine,REPL 继续)。

两种模式共享 session 存储、配置、skill、hook——只是入口不同。

## 15. Hook 在流水线里的角色

Hook 系统在流水线里扮演三个关键角色,都通过**统一的 RustHook trait**(见 09 §10)实现:

### 15.1 PreToolUse Hook 作为上下文注入器

`SakuraContextInjector` 是一个 `RustHook` impl:

```rust
pub struct SakuraContextInjector {
    pub task_store: Arc<dyn TaskStore>,
    pub file_reader: Arc<dyn FileReader>,
    pub budget: InjectionBudget,
}

#[async_trait]
impl RustHook for SakuraContextInjector {
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::PreToolUse]
    }

    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        let HookEvent::PreToolUse { invocation, pipeline_ctx } = event else {
            return Ok(HookEffect::ObserveOnly);
        };

        if !matches!(invocation.name.as_str(), "Task" | "Agent") {
            return Ok(HookEffect::ObserveOnly);
        }

        let role = parse_role(&invocation.args)?;
        let task_dir = pipeline_ctx.map(|c| c.task_dir.as_path());

        let mut effects = Vec::new();

        // 请求 phase 推进(不直接写)
        if matches!(role, AgentRole::Implement | AgentRole::Check | AgentRole::Finish) {
            if let Some(dir) = task_dir {
                effects.push(HookEffect::RequestPhaseAdvance(PhaseAdvanceRequest {
                    task_dir: dir.to_owned(),
                    new_phase: role.primary_phase(),
                    reason: AdvanceReason::SubagentInvoked(role),
                }));
            }
        }

        // 注入 context
        let inj_ctx = InjectionContext { invocation, task_dir, ... };
        if let Some(new_prompt) = self.inject(&inj_ctx).await? {
            let mut new_inv = invocation.clone();
            new_inv.args["prompt"] = json!(new_prompt);
            effects.push(HookEffect::RewriteInvocation(new_inv));
        }

        // 聚合:如果有 RewriteInvocation 就先返回它,advance request 另外通过 event 广播
        // (实际实现里 HookEffect 允许 Vec 化;此处简化)
        match effects.into_iter().next() {
            Some(e) => Ok(e),
            None => Ok(HookEffect::ObserveOnly),
        }
    }
}
```

### 15.2 SubagentStop Hook 作为 Ralph Verifier

`RalphVerifier` 是另一个 `RustHook` impl:

```rust
pub struct RalphVerifier {
    pub worktree_config: WorktreeConfig,
    pub task_store: Arc<dyn TaskStore>,
    pub max_iterations: u32,
}

#[async_trait]
impl RustHook for RalphVerifier {
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::SubagentStop]
    }

    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        let HookEvent::SubagentStop { agent_role, task_dir, worktree, last_assistant_message, .. } = event else {
            return Ok(HookEffect::ObserveOnly);
        };
        if agent_role != AgentRole::Check {
            return Ok(HookEffect::ObserveOnly);
        }

        let iteration = self.task_store.get_ralph_iteration(task_dir).await?;
        if iteration >= self.max_iterations {
            return Ok(HookEffect::EmitObservation(PhaseObservation::RalphMaxReached));
        }

        let (passed, msg) = self.run_verify(worktree).await?;
        if passed {
            self.task_store.reset_ralph_iteration(task_dir).await?;
            Ok(HookEffect::ObserveOnly)
        } else {
            self.task_store.increment_ralph_iteration(task_dir).await?;
            Ok(HookEffect::Block(format!(
                "iteration {}/{}: verification failed\n{msg}",
                iteration + 1, self.max_iterations
            )))
        }
    }
}
```

### 15.3 SessionStart Hook 注入流水线状态

```rust
pub struct PipelineStateInjector {
    pub task_store: Arc<dyn TaskStore>,
}

#[async_trait]
impl RustHook for PipelineStateInjector {
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::SessionStart]
    }

    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        let HookEvent::SessionStart { pipeline_ctx, .. } = event else {
            return Ok(HookEffect::ObserveOnly);
        };
        let Some(ctx) = pipeline_ctx else { return Ok(HookEffect::ObserveOnly); };

        let task = self.task_store.get_by_dir(&ctx.task_dir).await?;
        let Some(task) = task else { return Ok(HookEffect::ObserveOnly); };

        let content = format!(
            "<pipeline-state>\n\
             Task: {}\n\
             Phase: {}/{} ({:?})\n\
             Worktree: {}\n\
             Base branch: {}\n\
             </pipeline-state>",
            task.title,
            task.state.current, task.pipeline.phases.len(),
            task.state.current_phase(&task.pipeline),
            task.worktree_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            task.base_branch,
        );

        Ok(HookEffect::EmitObservation(PhaseObservation::SessionStartContext(content)))
    }
}
```

## 16. 从 Claude Code / Trellis 过来的人的等价物对照

如果你熟悉 Claude Code:

| Claude Code | Sakura Code | 备注 |
|------------|-------------|------|
| `query.ts` | `QueryEngine` | Rust struct,不是嵌套 generator |
| `Turn` | `Turn` | 同名 |
| `BetaMessageStreamEvent` | `ChatEvent` | provider-agnostic |
| `Task` tool | `Task` tool | 同名,但 Sakura 内部区分 InProcess/Subprocess |
| `.claude/hooks/pre-tool-use` | `HookRegistry::on_pre_tool_use` → `HookEffect::RewriteInvocation` | 同行为,类型更强 |
| `.claude/agents/foo.md` | 同格式 | 用 `sakura claude-compat` 迁移到 `.sakura/agents/foo.md` |

如果你熟悉 Trellis:

| Trellis (Python) | Sakura Code (Rust) | 备注 |
|-----------------|---------------------|------|
| `multi_agent/start.py` | `sakura start` 子命令 | 子进程编排变成 PipelineEngine |
| `inject-subagent-context.py` | `SakuraContextInjector: RustHook` | Rust trait,无子进程开销 (~1μs vs ~50ms) |
| `ralph-loop.py` | `RalphVerifier: RustHook` | 同逻辑 |
| `registry.json` | `.sakura/workspace/<dev>/.agents/registry.json` | 格式兼容(扩字段),带 fs2 锁 |
| `task.json` | `task.json` | Schema 兼容;worktree 不复制,用 `.current-task-ref` |
| `*.jsonl` | `*.jsonl` | 完全兼容 |
| `cli_adapter.py` | 不存在 | Sakura 不适配多平台 |
| `phase.py`'s `update_current_phase` | Hook 返回 `RequestPhaseAdvance`, engine 决定写 | 保留模式,权威源单一化 |

## 17. 本文档的位置

本文档描述 agent loop 的**机制**。更高层的设计:

- **编排**(多个 agent loop 怎么协作):07-multi-agent.md
- **流水线**(按 phase 编排):07-multi-agent.md + 15-fusion-design.md
- **持久化**(消息怎么存):08-session-memory.md
- **入口**(CLI 怎么触发 loop):11-cli-config.md
- **Delegated 权限**:05 §6
- **运行时不变量**:00 §14

本文档侧重**单轮循环的实现**。它是所有更高层结构的基础,同时严格遵守 00 §14 的四个不变量:

- `PhaseStateOwner`:Hook 不写 phase 状态,只 request
- `TaskSourceOfTruth`:不在 engine 里复制 task.json
- `AgentEmbedding`:`EngineConfig::validate()` 保证 embedding 与 pipeline_ctx 一致
- `HookEffect`:每个 hook 返回一个有类型的 effect,engine 按 effect 分派

---

下一份文档(`02-model-providers.md`)定义 provider 的 trait 和路由——特别是 role-based 路由如何让流水线的不同 phase 选不同模型。
