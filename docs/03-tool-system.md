# 03. Sakura Code · 工具系统

本文档规定 `sakura-tool`(trait 和执行机构)加上各工具实现 crate(`sakura-tools-fs`、`-shell`、`-web`、`-agent`、`-util`)。工具是 agent 的手:每次编辑、每个 shell 命令、每次 web 抓取都流经这里定义的管道。

**本次修订要点**(回应审查 §4):

- **`SideEffects::Delegated(DelegatedScope)` 代替 `None` 用于 Agent/Task 工具**(本 §2)——关闭提权隧道。
- **权限只在 executor 层评估一次**,tool 内部通过 `ToolContext::permission_decision` 读结果,不再重复 check(本 §4)。
- **`resource_key(&args)` 作为 Tool trait 必要方法**(本 §2)——闭合并发模型。
- **`TaskManager` 区分 `TaskBacking::InProcess`/`Subprocess`**(本 §12.5)——不错写 PID。
- **后台 `Task` tool 的生命周期 = sakura 进程生命周期**(本 §14)——明示非目标。
- **融合要点**:本文档新增 **`Task` / `TaskOutput` / `TaskStop` 三件套**的详细规范——这是流水线 spawn subagent 的底层 API,也是 Trellis 的 `Task` 工具在 Sakura 侧的类型化重构。

---

## 1. 需求

- **provider 中立的 tool 描述**。工具 schema 是 JSON Schema(Draft-7)。不泄露 Anthropic / OpenAI / Gemini 特定格式。
- **默认安全**。每次工具调用走权限管道。工具不能绕过。**含子 agent 工具**:Agent/Task 的 Delegated 能力包必须通过权限审批。
- **流式优先**。tool 发 progress event;TUI 显示 live diff、live bash 输出、Read 大文件的 live 进度。tool 可以随时中止。
- **能并发就并发**。Read / Glob / Grep 并发安全;Bash / FileEdit / Write 按资源键并发。注册表和执行器尊重 hint。
- **可插拔**。MCP tool(06-mcp.md)、插件 tool(09-plugins-skills.md)、WASM tool 作为一等公民加入注册表。
- **可观测**。每次 tool 调用发 `tracing::Span`,含 input hash、duration、outcome、resource_key。破坏性调用 `INFO` 级别 log。
- **可测**。每个内置 tool 有单元测试(对 fake `ToolContext`)和集成测试(对真实文件系统/进程)。

### 1.1 非需求

- **不在独立进程里跑 tool**。tool 是链接进二进制的 Rust 代码。沙盒(对 shell 而言)是 per-call。
- **不在自己二进制里实现 tool 作者工具**。作者用 `sakura-plugin-sdk` WASM crate 或 MCP 协议。
- **后台 Task 不跨进程持久化**。sakura 进程退出后,所有 `Task(run_in_background: true)` spawn 的 task 消失(见 §14 的详细说明)。

### 1.2 融合新增的硬约束

- **`Task` / `TaskOutput` / `TaskStop` 三件套**是流水线的基石。它们必须:
  - 透明地配合 `ContextInjector`——当 AI 调用 Task 时,PreToolUse Hook 改写 prompt 注入上下文(见 01 §15.1)。
  - 支持后台运行(`run_in_background: true`)——子 agent 独立进程/task 跑,返回 task_id。
  - 区分 `InProcess`(同进程 JoinHandle)和 `Subprocess`(独立 PID)两种后端,Registry 只记 Subprocess 的 PID。
  - 通过 `SideEffects::Delegated` 参与权限链,不绕过。

## 2. Tool trait

```rust
// crates/sakura-tool/src/lib.rs

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[async_trait]
pub trait Tool: Send + Sync {
    /// 工具名(供 AI 调用)。
    fn name(&self) -> &str;

    /// JSON Schema 描述的参数。
    fn schema(&self) -> Value;

    /// 人类可读描述(进入 system prompt 的 tool list)。
    fn description(&self) -> &str;

    /// 并发安全性提示。
    fn concurrency(&self) -> ConcurrencyHint;

    /// 副作用级别(权限判断用)。
    fn side_effects(&self) -> SideEffects;

    /// 资源键(ByResource 并发时用,冲突按 key 排队)。
    /// 默认 None 表示"无资源约束,按 Exclusive/Safe 处理"。
    fn resource_key(&self, _args: &Value) -> Option<ResourceKey> {
        None
    }

    /// 执行工具。
    async fn run(
        &self,
        args: Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolResult, ToolError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConcurrencyHint {
    Safe,                 // 和任何工具并发安全(Read、Glob、Grep)
    Exclusive,            // 独占(整个 turn 里只能一个)
    ByResource,           // 按 resource_key 区分(Edit 同文件冲突,不同文件可并行)
}

/// SideEffects 类型,含 **Delegated** 变体以修复审查 §4.2 指出的提权洞。
#[derive(Debug, Clone)]
pub enum SideEffects {
    None,                                      // Read、Glob、Grep 等
    LocalWrite,                                // Write、Edit、NotebookEdit
    Shell { classification: Option<RiskClass> }, // Bash 等,含 AST 分类
    Network,                                   // WebFetch、WebSearch、MCP tool
    Destructive,                               // 高风险,如删除、覆盖关键文件
    Delegated(DelegatedScope),                 // ★ Agent / Task 等,子会做更多事
}

/// 一次 Agent/Task 调用授予子 agent 的能力包。
/// 由 permission 管道审批,不能超过父 scope。
#[derive(Debug, Clone)]
pub struct DelegatedScope {
    pub max_permission_mode: PermissionMode,
    pub max_write_paths: PathSet,
    pub max_tool_set: BTreeSet<String>,
    pub max_network: NetworkPolicy,
    pub max_shell: ShellPolicy,
    pub max_budget: CostBudget,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Ord, PartialOrd)]
pub enum ResourceKey {
    FilePath(PathBuf),          // Read/Write/Edit 用
    BashSession(String),        // BashOutput/KillShell 按 shell_id
    TaskId(TaskId),             // TaskOutput/TaskStop 按 task_id
    McpConnection(String),      // per-server 串行
    Other(String),              // 插件自定义
}

pub struct ToolContext {
    pub cwd: PathBuf,
    pub project_root: PathBuf,
    pub session_id: SessionId,
    pub invocation_id: ToolUseId,
    pub cancel: CancellationToken,
    pub progress_tx: mpsc::Sender<ToolProgress>,
    pub permission: Arc<PermissionPipeline>,
    pub permission_decision: PermissionDecision,  // ★ 已由 executor 解析,tool 只读
    pub budget: Arc<CostBudget>,
    pub mcp: Arc<McpManager>,
    pub pipeline: Option<Arc<PipelineContext>>,
    pub phase_advance_tx: Option<mpsc::Sender<PhaseAdvanceRequest>>, // ★ Hook 用来请求 advance
    pub observation_tx: Option<mpsc::Sender<PhaseObservation>>,
    pub worktree_manager: Option<Arc<dyn WorktreeManagerHandle>>,
    pub task_manager: Arc<TaskManager>,
    pub delegated_capability: Option<DelegatedCapability>, // ★ 若由 Agent/Task 工具创建
}

pub enum ToolProgress {
    LogLine(String),
    Diff { path: PathBuf, patch: String },
    Bytes { transferred: u64, total: Option<u64> },
    Agent { phase: String, detail: Option<String> },
    Custom(serde_json::Value),
}

pub enum ToolResult {
    Text(String),
    Json(serde_json::Value),
    Multi(Vec<ToolResultPart>),
    Blocked(String),
    Cancelled,
    Error(String),
}

pub enum ToolResultPart {
    Text(String),
    Image { mime_type: String, data: Vec<u8> },
    Reference { kind: String, value: String },
}
```

**设计决策**:

- `SideEffects::Delegated(scope)`:这是本次修订的核心安全修复。Agent/Task 不再报 `None`,它们报一个**能力包**。Permission 管道对 Delegated 做特殊处理(见 05 §6.2):它把 Delegated 视为"一次需要审批的能力授予",而不是"这个工具自己无副作用"。
- `resource_key` 作为 trait 方法:每个 tool 自己知道冲突的维度(Read 是 file path,Bash background 是 shell id),executor 据此统一排队。
- `permission_decision` 透传:Executor 已经评估了一次,tool 不再重复 check,避免双走(审查 §4.1 的修正)。

## 3. Tool 注册表

```rust
pub struct ToolRegistry {
    builtin: BTreeMap<String, Arc<dyn Tool>>,
    mcp: BTreeMap<String, Arc<dyn Tool>>,
    plugin: BTreeMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self { builtin: BTreeMap::new(), mcp: BTreeMap::new(), plugin: BTreeMap::new() }
    }

    pub fn register_builtin(&mut self, tool: Arc<dyn Tool>) {
        self.builtin.insert(tool.name().into(), tool);
    }

    pub fn register_mcp(&mut self, tool: Arc<dyn Tool>) {
        self.mcp.insert(tool.name().into(), tool);
    }

    pub fn register_plugin(&mut self, tool: Arc<dyn Tool>) {
        self.plugin.insert(tool.name().into(), tool);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.builtin.get(name)
            .or_else(|| self.mcp.get(name))
            .or_else(|| self.plugin.get(name))
            .cloned()
    }

    pub fn list(&self) -> Vec<ToolSpec> {
        self.builtin.values()
            .chain(self.mcp.values())
            .chain(self.plugin.values())
            .map(|t| ToolSpec::from(&**t))
            .collect()
    }

    pub fn filter(&self, allowlist: &BTreeSet<String>) -> Self {
        let filter = |map: &BTreeMap<String, Arc<dyn Tool>>| -> BTreeMap<String, Arc<dyn Tool>> {
            map.iter()
                .filter(|(k, _)| allowlist.contains(k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        Self {
            builtin: filter(&self.builtin),
            mcp: filter(&self.mcp),
            plugin: filter(&self.plugin),
        }
    }
}
```

## 4. StreamingToolExecutor(权限单点评估)

见 `01-agent-loop.md §7` 的完整实现。这里强调**权限只在 executor 层评估一次**:

```rust
impl StreamingToolExecutor {
    pub async fn start(
        &mut self, invocation: ToolUseInvocation, mut ctx: ToolContext,
    ) -> Result<(), AgentError> {
        // 1. PreToolUse hook → HookEffect
        let effect = self.hooks.on_pre_tool_use(&invocation).await?;
        let invocation = match effect {
            HookEffect::ObserveOnly => invocation,
            HookEffect::RewriteInvocation(new) => {
                self.hooks.after_modify(&invocation, &new).await?;
                new
            }
            HookEffect::Block(reason) => {
                return self.emit_synthetic(invocation.id, ToolResult::Blocked(reason));
            }
            HookEffect::RequestPhaseAdvance(req) => {
                if let Some(tx) = &ctx.phase_advance_tx { tx.send(req).await.ok(); }
                invocation
            }
            HookEffect::EmitObservation(obs) => {
                if let Some(tx) = &ctx.observation_tx { tx.send(obs).await.ok(); }
                invocation
            }
        };

        // 2. 权限评估(包含 Delegated 的特殊处理)
        let tool = self.tools.get(&invocation.name)
            .ok_or_else(|| AgentError::ToolNotFound(invocation.name.clone()))?;
        let req = PermissionRequest::from_invocation(&invocation, &tool);
        let decision = self.permission.evaluate(&req).await?;
        if let PermissionDecision::Deny { reason } = &decision {
            return self.emit_synthetic(invocation.id, ToolResult::Blocked(reason.clone()));
        }
        ctx.permission_decision = decision.clone();

        // 3. 如果是 Delegated,把子 capability 塞进 ctx
        if let SideEffects::Delegated(scope) = tool.side_effects() {
            if let PermissionDecision::AllowWithDelegation { capability } = decision {
                ctx.delegated_capability = Some(capability);
            } else {
                // Delegated tool 必须产出 AllowWithDelegation 才能 run
                return self.emit_synthetic(invocation.id,
                    ToolResult::Blocked("delegated tool requires approved capability".into()));
            }
        }

        // 4. 并发/资源排队
        let resource_key = tool.resource_key(&invocation.args);
        match tool.concurrency() {
            ConcurrencyHint::Safe => { /* 直接 spawn */ }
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

        // 5. spawn
        let tool_id = invocation.id;
        let tool_clone = tool.clone();
        let args = invocation.args.clone();
        self.join_set.spawn(async move {
            let result = tool_clone.run(args, &mut ctx).await;
            (tool_id, result)
        });

        Ok(())
    }
}
```

**关键**:Tool 内部 `run()` 收到的 `ctx.permission_decision` 已经是最终结果,tool 不再调 `permission.evaluate()`。这修正了审查 §4.1 的双走问题。

## 5. 内置 Tool 列表

### 5.1 文件系统(sakura-tools-fs)

- **Read**:读文件,带 offset/limit,图片/PDF 支持。
- **Write**:写文件(需先 Read 过)。
- **Edit**:字符串精确替换。
- **Glob**:文件名模式匹配。
- **Grep**:内容搜索(用 ripgrep crate)。
- **NotebookEdit**:Jupyter notebook 编辑。

### 5.2 Shell(sakura-tools-shell)

- **Bash**:带 AST 分类的 shell 执行。
- **BashOutput**:获取后台 bash 输出。
- **KillShell**:停止后台 shell。

### 5.3 Web(sakura-tools-web)

- **WebFetch**:抓取 URL 内容并用小模型提取。
- **WebSearch**:web 搜索(默认用 DuckDuckGo 或可插拔)。

### 5.4 Agent(sakura-tools-agent)★ 流水线核心

- **Agent**:spawn 一次性 subagent(一次性 fork)。`side_effects = Delegated`。
- **Task**:spawn 后台 task(带 task_id 返回)。`side_effects = Delegated`。
- **TaskOutput**:从 task_id 取结果。`side_effects = None`。
- **TaskStop**:停止 task。`side_effects = None`。
- **SendMessage**:向 teammate 发消息。
- **TeamCreate** / **TeamDelete**:管理 team。

### 5.5 Util(sakura-tools-util)

- **TodoWrite**:更新 todo 列表。
- **AskUserQuestion**:问用户选择。
- **Skill**:调用 skill。
- **Sleep**:延时。
- **ScheduleWakeup**:定时提醒。

## 6. Read 工具的设计

```rust
pub struct ReadTool;

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str { "Read" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Safe }
    fn side_effects(&self) -> SideEffects { SideEffects::None }
    fn description(&self) -> &str { include_str!("descriptions/read.md") }
    fn schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "required": ["file_path"],
            "properties": {
                "file_path": { "type": "string" },
                "offset": { "type": "integer", "minimum": 0 },
                "limit": { "type": "integer", "minimum": 1 },
                "pages": { "type": "string" },
            }
        })
    }
    fn resource_key(&self, _args: &Value) -> Option<ResourceKey> {
        // Read 本身并发安全,不需要 key(Safe hint 已经允许任意并行)
        None
    }
    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: ReadArgs = serde_json::from_value(args)?;
        let path = resolve_path(&ctx.cwd, &args.file_path)?;
        // 权限已由 executor 评估,这里不再 check
        let result = match detect_file_kind(&path) {
            FileKind::Text => read_text(&path, args.offset, args.limit, &ctx.cancel).await?,
            FileKind::Image => read_image(&path).await?,
            FileKind::Pdf => read_pdf(&path, args.pages.as_deref()).await?,
            FileKind::Notebook => read_notebook(&path).await?,
            FileKind::Binary => return Err(ToolError::BinaryNotSupported(path)),
        };
        Ok(result)
    }
}
```

## 7. Write 工具

```rust
pub struct WriteTool {
    state: Arc<ReadTracker>,
}

#[async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str { "Write" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::ByResource }
    fn side_effects(&self) -> SideEffects { SideEffects::LocalWrite }

    fn resource_key(&self, args: &Value) -> Option<ResourceKey> {
        args.get("file_path").and_then(|v| v.as_str())
            .map(|s| ResourceKey::FilePath(PathBuf::from(s)))
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: WriteArgs = serde_json::from_value(args)?;
        let path = resolve_path(&ctx.cwd, &args.file_path)?;
        if path.exists() && !self.state.was_read(&ctx.session_id, &path) {
            return Err(ToolError::MustReadFirst(path));
        }
        tokio::fs::write(&path, &args.content).await?;
        Ok(ToolResult::Text(format!("Wrote {} bytes to {}", args.content.len(), path.display())))
    }
}
```

## 8. Edit 工具

```rust
pub struct EditTool {
    state: Arc<ReadTracker>,
}

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str { "Edit" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::ByResource }
    fn side_effects(&self) -> SideEffects { SideEffects::LocalWrite }

    fn resource_key(&self, args: &Value) -> Option<ResourceKey> {
        args.get("file_path").and_then(|v| v.as_str())
            .map(|s| ResourceKey::FilePath(PathBuf::from(s)))
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: EditArgs = serde_json::from_value(args)?;
        let path = resolve_path(&ctx.cwd, &args.file_path)?;
        if !self.state.was_read(&ctx.session_id, &path) {
            return Err(ToolError::MustReadFirst(path));
        }
        let content = tokio::fs::read_to_string(&path).await?;
        if !content.contains(&args.old_string) {
            return Err(ToolError::OldStringNotFound);
        }
        let new_content = if args.replace_all {
            content.replace(&args.old_string, &args.new_string)
        } else {
            let count = content.matches(&args.old_string).count();
            if count > 1 {
                return Err(ToolError::OldStringAmbiguous(count));
            }
            content.replacen(&args.old_string, &args.new_string, 1)
        };
        ctx.progress_tx.send(ToolProgress::Diff {
            path: path.clone(),
            patch: make_unified_diff(&content, &new_content),
        }).await.ok();
        tokio::fs::write(&path, &new_content).await?;
        Ok(ToolResult::Text(format!("Edited {}", path.display())))
    }
}
```

## 9. Bash 工具

```rust
pub struct BashTool {
    classifier: Arc<BashClassifier>,
    sandbox: Arc<SandboxManager>,
    shell_manager: Arc<ShellManager>,
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str { "Bash" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Exclusive }
    fn side_effects(&self) -> SideEffects {
        // 无法在 compile-time 知道 classification,在 tool trait 层返回 neutral
        // executor 会调 classifier.classify 并把结果写入 invocation metadata
        SideEffects::Shell { classification: None }
    }

    fn resource_key(&self, args: &Value) -> Option<ResourceKey> {
        // 后台 shell 按 shell_id 区分
        args.get("shell_id").and_then(|v| v.as_str())
            .map(|s| ResourceKey::BashSession(s.to_string()))
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: BashArgs = serde_json::from_value(args)?;
        let classification = self.classifier.classify(&args.command)?;

        // 权限已由 executor 评估(基于 classification)。这里直接跑。
        let sandbox = self.sandbox.create(&ctx.project_root, classification).await?;

        if args.run_in_background {
            let shell_id = self.shell_manager.spawn(args.command, sandbox).await?;
            Ok(ToolResult::Json(serde_json::json!({"shell_id": shell_id, "status": "running"})))
        } else {
            let output = self.run_sync(&args.command, sandbox, args.timeout, &ctx.progress_tx, &ctx.cancel).await?;
            Ok(ToolResult::Text(output))
        }
    }
}
```

## 10. WebFetch 工具

```rust
pub struct WebFetchTool {
    client: reqwest::Client,
    extractor: Arc<dyn ContentExtractor>,
}

#[async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str { "WebFetch" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Safe }
    fn side_effects(&self) -> SideEffects { SideEffects::Network }
    // ...
}
```

## 11. WebSearch 工具

默认用 DuckDuckGo HTML 解析(没有 API key)。可以通过 config 换成 Tavily、Brave 或 Exa。`side_effects = Network`。

## 12. Agent Tool 三件套(流水线核心)

### 12.1 Agent 工具(一次性)

```rust
pub struct AgentTool {
    engine: Arc<QueryEngine>,
    agent_registry: Arc<AgentRegistry>,  // 加载 .sakura/agents/<name>.md
}

#[async_trait]
impl Tool for AgentTool {
    fn name(&self) -> &str { "Agent" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Safe }

    /// ★ 关键修改:返回 Delegated,不再是 None。
    fn side_effects(&self) -> SideEffects {
        SideEffects::Delegated(DelegatedScope {
            // 实际 scope 在 run() 时根据 subagent_type / agent definition 动态构造
            // trait 层的声明只是占位,真实审批在 permission evaluate 时做
            max_permission_mode: PermissionMode::Default,
            max_write_paths: PathSet::All,
            max_tool_set: BTreeSet::new(),  // 空 = 保守,permission 管道会填实际值
            max_network: NetworkPolicy::All,
            max_shell: ShellPolicy::All,
            max_budget: CostBudget::default(),
        })
    }

    fn description(&self) -> &str { include_str!("descriptions/agent.md") }
    fn schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "required": ["subagent_type", "prompt", "description"],
            "properties": {
                "subagent_type": { "type": "string" },
                "prompt": { "type": "string" },
                "description": { "type": "string" },
                "model": { "type": "string" },
                "isolation": { "type": "string", "enum": ["worktree"] },
                "run_in_background": { "type": "boolean" }
            }
        })
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: AgentArgs = serde_json::from_value(args)?;

        // ctx.delegated_capability 由 executor 在 permission evaluate 时填充
        let capability = ctx.delegated_capability.clone()
            .ok_or(ToolError::MissingDelegatedCapability)?;

        // 如果要求 worktree 隔离
        let cwd = if args.isolation.as_deref() == Some("worktree") {
            let wt_mgr = ctx.worktree_manager.clone()
                .ok_or(ToolError::WorktreeUnavailable)?;
            let handle = wt_mgr.create(&format!("agent/{}", uuid::Uuid::new_v4().simple())).await?;
            handle.path.clone()
        } else {
            ctx.cwd.clone()
        };

        let subagent = self.engine.fork_subagent(capability, UserPrompt::text(&args.prompt)).await?;

        if args.run_in_background {
            let task_id = TaskId::new();
            ctx.task_manager.register_in_process(task_id.clone(), subagent).await?;
            return Ok(ToolResult::Json(serde_json::json!({
                "task_id": task_id.to_string(),
                "status": "running",
                "backing": "in_process",
            })));
        }

        let summary = subagent.join().await?;
        Ok(ToolResult::Text(summary.final_message))
    }
}
```

### 12.2 Task 工具(后台 task)

```rust
pub struct TaskTool {
    engine: Arc<QueryEngine>,
}

#[async_trait]
impl Tool for TaskTool {
    fn name(&self) -> &str { "Task" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Safe }
    fn side_effects(&self) -> SideEffects {
        SideEffects::Delegated(DelegatedScope { /* 同 Agent */ ..Default::default() })
    }
    fn description(&self) -> &str { include_str!("descriptions/task.md") }
    fn schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "required": ["subagent_type", "prompt"],
            "properties": {
                "subagent_type": { "type": "string" },
                "prompt": { "type": "string" },
                "model": { "type": "string" },
                "timeout_ms": { "type": "integer" },
            }
        })
    }
    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        // prompt 可能已经被 PreToolUse Hook(ContextInjector)改写了
        let args: TaskArgs = serde_json::from_value(args)?;
        let capability = ctx.delegated_capability.clone()
            .ok_or(ToolError::MissingDelegatedCapability)?;

        let subagent = self.engine.fork_subagent(capability, UserPrompt::text(&args.prompt)).await?;
        let task_id = TaskId::new();
        ctx.task_manager.register_in_process(task_id.clone(), subagent).await?;

        Ok(ToolResult::Json(serde_json::json!({
            "task_id": task_id.to_string(),
            "status": "running",
            "backing": "in_process",
        })))
    }
}
```

### 12.3 TaskOutput 工具

```rust
pub struct TaskOutputTool;

#[async_trait]
impl Tool for TaskOutputTool {
    fn name(&self) -> &str { "TaskOutput" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Safe }
    fn side_effects(&self) -> SideEffects { SideEffects::None }
    fn resource_key(&self, args: &Value) -> Option<ResourceKey> {
        args.get("task_id").and_then(|v| v.as_str())
            .and_then(|s| TaskId::parse(s).ok())
            .map(ResourceKey::TaskId)
    }
    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: TaskOutputArgs = serde_json::from_value(args)?;
        let task_id = TaskId::parse(&args.task_id)?;
        let task = ctx.task_manager.get(&task_id).await?
            .ok_or(ToolError::TaskNotFound(args.task_id))?;
        if args.block {
            let timeout = Duration::from_millis(args.timeout.unwrap_or(30000));
            let result = task.wait_with_timeout(timeout).await?;
            Ok(ToolResult::Text(result.final_message))
        } else {
            let status = task.status();
            Ok(ToolResult::Json(serde_json::json!({
                "status": status,
                "output_so_far": task.output_so_far(),
            })))
        }
    }
}
```

### 12.4 TaskStop 工具

```rust
pub struct TaskStopTool;

#[async_trait]
impl Tool for TaskStopTool {
    fn name(&self) -> &str { "TaskStop" }
    fn concurrency(&self) -> ConcurrencyHint { ConcurrencyHint::Safe }
    fn side_effects(&self) -> SideEffects { SideEffects::None }
    fn resource_key(&self, args: &Value) -> Option<ResourceKey> {
        args.get("task_id").and_then(|v| v.as_str())
            .and_then(|s| TaskId::parse(s).ok())
            .map(ResourceKey::TaskId)
    }
    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let args: TaskStopArgs = serde_json::from_value(args)?;
        let task_id = TaskId::parse(&args.task_id)?;
        ctx.task_manager.stop(&task_id).await?;
        Ok(ToolResult::Text(format!("Stopped task {task_id}")))
    }
}
```

### 12.5 TaskManager(区分 InProcess vs Subprocess)

修正审查 §4.3 指出的"PID 写成当前宿主 PID"问题:

```rust
pub struct TaskManager {
    tasks: Arc<RwLock<BTreeMap<TaskId, TaskEntry>>>,
    registry: Arc<Registry>,
}

pub struct TaskEntry {
    pub id: TaskId,
    pub backing: TaskBacking,
    pub started_at: DateTime<Utc>,
    pub metadata: TaskMetadata,
}

pub enum TaskBacking {
    /// 同进程 JoinHandle。is_alive 检查 handle.is_finished()。
    /// **不写 PID 到 Registry**(PID 是父进程的,没意义)。
    InProcess {
        handle: JoinHandle<ToolResult>,
        cancel: CancellationToken,
    },
    /// 独立子进程,有自己的 PID。写 Registry。
    Subprocess {
        child: Arc<Mutex<Child>>,
        pid: u32,
    },
}

impl TaskManager {
    pub async fn register_in_process(
        &self, id: TaskId, subagent: SubagentHandle,
    ) -> Result<(), TaskError> {
        let entry = TaskEntry {
            id: id.clone(),
            backing: TaskBacking::InProcess {
                handle: subagent.join,
                cancel: subagent.cancel,
            },
            started_at: Utc::now(),
            metadata: TaskMetadata::default(),
        };
        self.tasks.write().await.insert(id.clone(), entry);
        // ★ 不写 Registry——in-process 没有独立 PID
        tracing::info!(task_id = %id, backing = "in_process", "task registered");
        Ok(())
    }

    pub async fn register_subprocess(
        &self, id: TaskId, child: Child, role: AgentRole, task_dir: PathBuf, session_id: Option<String>,
    ) -> Result<(), TaskError> {
        let pid = child.id().ok_or(TaskError::NoPid)?;
        let entry = TaskEntry {
            id: id.clone(),
            backing: TaskBacking::Subprocess {
                child: Arc::new(Mutex::new(child)),
                pid,
            },
            started_at: Utc::now(),
            metadata: TaskMetadata { role, task_dir: task_dir.clone(), ..Default::default() },
        };
        self.tasks.write().await.insert(id.clone(), entry);

        // ★ 只对 Subprocess 注册到 registry
        self.registry.add(AgentEntry {
            id: id.to_string(),
            pid,
            started_at: Utc::now(),
            role,
            task_dir,
            worktree_path: Default::default(),
            platform: "sakura".into(),
            session_id,
        }).await?;

        Ok(())
    }

    pub async fn is_alive(&self, id: &TaskId) -> bool {
        let tasks = self.tasks.read().await;
        match tasks.get(id) {
            None => false,
            Some(entry) => match &entry.backing {
                TaskBacking::InProcess { handle, .. } => !handle.is_finished(),
                TaskBacking::Subprocess { pid, .. } => unsafe {
                    #[cfg(unix)]
                    { libc::kill(*pid as i32, 0) == 0 }
                    #[cfg(not(unix))]
                    { true /* Windows 实现省略 */ }
                },
            }
        }
    }

    pub async fn stop(&self, id: &TaskId) -> Result<(), TaskError> {
        let mut tasks = self.tasks.write().await;
        if let Some(entry) = tasks.remove(id) {
            match entry.backing {
                TaskBacking::InProcess { handle, cancel } => {
                    cancel.cancel();
                    // 让 handle 完成(最多 5s)
                    tokio::time::timeout(Duration::from_secs(5), handle).await.ok();
                }
                TaskBacking::Subprocess { child, .. } => {
                    let mut c = child.lock().await;
                    c.kill().await.ok();
                    c.wait().await.ok();
                    self.registry.remove_by_id(&id.to_string()).await?;
                }
            }
        }
        Ok(())
    }
}
```

## 13. Task 三件套和 ContextInjector 的配合

这是流水线最精妙的交互点:

```
AI(dispatch agent 或 plan agent)生成 tool_use:
  { name: "Task",
    args: {
      subagent_type: "implement",
      prompt: "Implement the feature described in prd.md",
      model: "opus"
    } }
  ↓
StreamingToolExecutor::start(invocation)
  ↓
HookRegistry::on_pre_tool_use(invocation)
  ↓ 发现是 Task 工具
SakuraContextInjector::handle (RustHook impl)
  ↓ 读 implement.jsonl
  ↓ 拼上 prd.md、info.md 内容
  ↓ 生成新 prompt:
    "# Implement Agent Task
     ## Your Context
     === .sakura/spec/backend/... ===
     [全文]
     === .sakura/tasks/.../prd.md ===
     [全文]
     ## Your Task
     Implement the feature described in prd.md
     ## Workflow
     1. Understand specs ..."
  ↓
HookEffect::RewriteInvocation(new_invocation_with_injected_prompt)
  ↓ 同时 HookEffect::RequestPhaseAdvance({new_phase: Implement, reason: SubagentInvoked(Implement)})
  ↓
Executor 吃 RewriteInvocation,更新 args
Executor 把 advance request 通过 phase_advance_tx 发给 PhaseRunner
  ↓
Permission 评估(Delegated 需要 AllowWithDelegation)
  ↓
TaskTool::run(new_invocation.args, ctx.with_capability)
  ↓
engine.fork_subagent(capability, UserPrompt::text(注入后的 prompt))
  ↓
新 QueryEngine 启动,prompt 已经是注入后的版本,scope 受 DelegatedCapability 约束
```

这个设计让 dispatch agent 的职责极简——它只要调 `Task(subagent_type="implement", prompt="简短指令")`,Hook 负责把完整上下文塞进去,permission 负责 scope 约束。

## 14. 后台 Task 生命周期(本次新增,回应审查 §4.5)

**明确的非目标**:`Task(run_in_background: true)` 产生的 task 不保证跨进程持久化。具体:

- sakura 进程活着:task 活着,可以 TaskOutput/TaskStop。
- sakura 进程退出(正常 or SIGKILL):
  - `TaskBacking::InProcess`:task 消失,JoinHandle 丢弃。
  - `TaskBacking::Subprocess`:子进程可能继续跑(看是否 `start_new_session`),但 registry 记录被视为孤儿,下次 sakura 启动会检测到 PID 并给用户报告。

流水线场景用的 `sakura start` 启动的 agent 是**独立**机制,不走 `Task` tool。它:

- spawn 独立子进程(新的 sakura --resume 会话)
- 注册到 Registry
- 有自己的 worktree / task.json 指向
- 跨进程持久化(sakura 退出后子进程继续)

两者**不要混淆**:

| | `Task(run_in_background: true)` | `sakura start <dir>` |
|---|------------------------------|------------------|
| 触发 | AI 在 REPL 里调 Task 工具 | 用户显式 CLI |
| 后端 | `InProcess` 或 `Subprocess`(实现选) | `Subprocess`,独立 session |
| 跨进程 | ❌(进程退出就消失) | ✓(注册到 Registry) |
| Registry | 仅 `Subprocess` 写 PID | 总是写 |
| Worktree | 可选(通过 `isolation` 参数) | 总是 |
| task.json | 不改 | 推进 phase |

文档清晰区分后,审查的担忧"后台任务跨进程丢失"就不成立——那不是 Task 工具的设计目标。要跨进程跑长任务,用 `sakura start`。

## 15. 所有内置 tool 的汇总表

| 工具 | crate | concurrency | side_effects | resource_key | 描述 |
|------|-------|-------------|--------------|--------------|------|
| Read | tools-fs | Safe | None | None | 读文件 |
| Write | tools-fs | ByResource | LocalWrite | FilePath | 写文件(需先 Read) |
| Edit | tools-fs | ByResource | LocalWrite | FilePath | 精确替换 |
| Glob | tools-fs | Safe | None | None | 文件名匹配 |
| Grep | tools-fs | Safe | None | None | 内容搜索 |
| NotebookEdit | tools-fs | ByResource | LocalWrite | FilePath | Notebook 编辑 |
| Bash | tools-shell | Exclusive | Shell{...} | BashSession | shell 执行 |
| BashOutput | tools-shell | Safe | None | BashSession | 后台 shell 输出 |
| KillShell | tools-shell | Safe | LocalWrite | BashSession | 停止 shell |
| WebFetch | tools-web | Safe | Network | None | 抓取 URL |
| WebSearch | tools-web | Safe | Network | None | web 搜索 |
| Agent | tools-agent | Safe | **Delegated** | None | 一次性 subagent |
| Task | tools-agent | Safe | **Delegated** | None | 后台 task spawn |
| TaskOutput | tools-agent | Safe | None | TaskId | 取 task 输出 |
| TaskStop | tools-agent | Safe | None | TaskId | 停止 task |
| SendMessage | tools-agent | Safe | Network | None | 给 teammate 发消息 |
| TeamCreate | tools-agent | ByResource | LocalWrite | Other("teams") | 建 team |
| TeamDelete | tools-agent | ByResource | LocalWrite | Other("teams") | 删 team |
| TodoWrite | tools-util | Safe | None | None | 更新 todo |
| AskUserQuestion | tools-util | Safe | None | None | 问用户 |
| Skill | tools-util | Safe | None | None | 调 skill |
| Sleep | tools-util | Safe | None | None | 延时 |
| ScheduleWakeup | tools-util | Safe | None | None | 定时 |

注:**Delegated** 的具体 scope 在 permission 评估时动态构造,不在 trait 层固定。

## 16. 工具错误

```rust
#[derive(thiserror::Error, Debug)]
pub enum ToolError {
    #[error("invalid args: {0}")]
    InvalidArgs(#[from] serde_json::Error),
    #[error("file not found: {0}")]
    FileNotFound(PathBuf),
    #[error("must read file before editing: {0}")]
    MustReadFirst(PathBuf),
    #[error("old_string not found")]
    OldStringNotFound,
    #[error("old_string ambiguous, {0} occurrences")]
    OldStringAmbiguous(usize),
    #[error("permission denied: {0}")]
    Denied(String),
    #[error("binary file not supported: {0}")]
    BinaryNotSupported(PathBuf),
    #[error("task not found: {0}")]
    TaskNotFound(String),
    #[error("timeout")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
    #[error("missing delegated capability in ctx")]
    MissingDelegatedCapability,
    #[error("worktree manager unavailable")]
    WorktreeUnavailable,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("network: {0}")]
    Network(#[from] reqwest::Error),
    #[error("sandbox: {0}")]
    Sandbox(String),
    #[error("other: {0}")]
    Other(String),
}
```

## 17. 测试

### 17.1 对每个 tool 的单元测试

```rust
#[tokio::test]
async fn test_read_tool() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("foo.txt");
    tokio::fs::write(&path, "hello").await.unwrap();

    let tool = ReadTool;
    let mut ctx = fake_context(&tmp).with_allow();
    let result = tool.run(
        serde_json::json!({"file_path": path.to_str().unwrap()}),
        &mut ctx,
    ).await.unwrap();

    match result {
        ToolResult::Text(content) => assert_eq!(content, "hello"),
        _ => panic!("expected Text"),
    }
}
```

### 17.2 对 Delegated 的测试(本次新增)

```rust
#[tokio::test]
async fn test_agent_tool_requires_delegated_capability() {
    let tool = AgentTool::new(test_engine(), test_agent_registry());
    let mut ctx = fake_context_no_delegation();   // delegated_capability = None
    let result = tool.run(
        serde_json::json!({
            "subagent_type": "implement",
            "prompt": "do it",
            "description": "test",
        }),
        &mut ctx,
    ).await;
    assert!(matches!(result, Err(ToolError::MissingDelegatedCapability)));
}

#[tokio::test]
async fn test_delegated_scope_enforced() {
    let tool = AgentTool::new(test_engine(), test_agent_registry());
    let mut ctx = fake_context().with_delegation(DelegatedCapability {
        child_scope: Scope { write_paths: PathSet::Only(vec![PathBuf::from("/tmp/x")]), ..Default::default() },
        child_tools: ["Read", "Write"].iter().map(|s| s.to_string()).collect(),
        max_permission_mode: PermissionMode::Default,
        budget: CostBudget::of_usd(0.10),
        network_policy: NetworkPolicy::None,
        shell_policy: ShellPolicy::None,
    });

    let result = tool.run(
        serde_json::json!({
            "subagent_type": "implement",
            "prompt": "write a file and spawn a shell",
            "description": "test",
        }),
        &mut ctx,
    ).await.unwrap();

    // 子 agent 确实跑了,但它内部调 Bash 会被拒(因为 shell_policy=None)
    // 断言 summary 里包含"shell denied"之类
}
```

### 17.3 对 Task 三件套的集成测试

```rust
#[tokio::test]
async fn test_task_spawn_and_output() {
    let harness = TestHarness::new().await;
    let task_tool = TaskTool::new(harness.engine.clone());

    let mut ctx = harness.tool_ctx().with_default_delegation();
    let spawn_result = task_tool.run(serde_json::json!({
        "subagent_type": "general-purpose",
        "prompt": "echo hi",
    }), &mut ctx).await.unwrap();

    let task_id = match spawn_result {
        ToolResult::Json(v) => v["task_id"].as_str().unwrap().to_string(),
        _ => panic!("expected Json"),
    };

    let output_tool = TaskOutputTool;
    let output = output_tool.run(serde_json::json!({
        "task_id": task_id, "block": true, "timeout": 5000,
    }), &mut ctx).await.unwrap();

    assert!(matches!(output, ToolResult::Text(_)));
}
```

### 17.4 并发 resource_key 测试

```rust
#[tokio::test]
async fn test_writes_to_same_file_serialized() {
    // 两个 Write 到同一个 path
    let executor = StreamingToolExecutor::new(...);
    let inv1 = invocation_write("/tmp/foo", "a");
    let inv2 = invocation_write("/tmp/foo", "b");

    executor.start(inv1).await.unwrap();
    executor.start(inv2).await.unwrap();  // 应该进 queue

    let results = executor.drain(CancellationToken::new()).await;
    assert_eq!(results.len(), 2);
    // 文件内容要么是 "a" 要么是 "b",但不会交错(因为串行)
    let content = tokio::fs::read_to_string("/tmp/foo").await.unwrap();
    assert!(content == "a" || content == "b");
}
```

## 18. 本文档位置

- **调用方**:agent loop(01-agent-loop.md §7)
- **权限**:permission pipeline(05-permissions.md §6 的 Delegated 处理)
- **MCP tool**:06-mcp.md
- **插件 tool**:09-plugins-skills.md
- **流水线**:07-multi-agent.md + 15-fusion-design.md
- **运行时不变量**:00 §14(SideEffects::Delegated 通过 HookEffect/PhaseAdvanceRequest 与 pipeline 协作)

---

下一份文档(`04-context-management.md`)定义上下文管理——特别是 **JSONL context manifest 的加载和注入**,以及严格模式 vs 宽松模式、Token 预算。
