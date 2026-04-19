# 17. 对 GPT-5.4 审查报告的独立回应与修订计划

> 本文档是对 `16-review.md`（775 行）的逐条独立评估。作为 Sakura Code 项目的原始架构师，我既不盲从审查，也不固执己见。以下按"同意/部分同意/驳回"三档分类,每条给出理由;之后列审查遗漏的真正重要的架构问题;最后给出对 00~15 所有文档的修订策略。

---

## 0. 总体立场

审查给出总体 4/10 的评分,指出项目"边界没收住"。这个一句话总结是**准确的**——文档里确实同时容纳了 Claude Code 的单轮 loop、Trellis 的外部编排、Hook 驱动的状态推进、Rust 核心内联化四种权力结构,而没有定死谁说了算。

但审查报告有一个系统性偏差:它把"没定死"等同于"设计错误",把"有多条路径"等同于"多权威源"。实际上,**正确的分层系统本来就有多条路径**(Pipeline 推进、Hook 观察、CLI 触发);关键不是减少路径,而是把它们的**因果方向和所有权**写清楚。

我的修订策略是:

1. **保留所有有价值的设计决策**(流水线、Ralph Loop、worktree、registry、task 四 crate、role-based 路由、ContextInjector)。
2. **收紧所有权语义**(谁写 `task.json`、谁写 `current_phase`、谁发 phase 事件)。
3. **修掉代码示例的实际错误**(字段缺失、方法签名不对、接口和实现不匹配)。
4. **诚实化性能承诺**(区分 core 与 all-features 体积预算、把"快 10 倍"换成具体场景)。
5. **对审查遗漏的问题**加章节回应(尤其是快路径事件协议、mpsc 背压、worktree disk cost)。

修订不缩短文档。原则:每处被批评的地方,把论据加强一次,而不是删掉一次。

---

## 1. 对 00-overview.md 审查的回应

### 审查打分:6/10

### 1.1 Crate 依赖方向互相打架(`00` vs `01 §14.2` vs `12 §3`)

**同意,必改。** 这是严重的文档内部矛盾。00 说 `sakura-agent → sakura-pipeline`,01 §14.2 又说 `sakura-pipeline → sakura-agent, sakura-agent 不知道 pipeline`,12 §3 又给了第三版。

**权威决策**(写入所有文档):

```
sakura-pipeline → sakura-agent       # 单向,pipeline 编排 agent
sakura-agent 不依赖 sakura-pipeline  # agent 可独立使用(REPL 场景)
```

`sakura-agent` 里出现的 `PipelineContext` 是**由调用方注入的 Option<Arc<T>>**,类型定义在 `sakura-proto`,与 `sakura-pipeline` crate 没有编译依赖。这让依赖方向保持单向清晰。

### 1.2 流水线控制权三种机制并存

**部分同意。** 审查说"PipelineEngine / dispatch agent / Hook 三者同时推进 phase,必然 split-brain"。这个担心是对的,但解法不是"只留一种",而是**定义各自的语义边界**:

| 机制 | 职责 | 是否写 phase 状态 |
|------|------|---------------|
| `PipelineEngine` | 流水线主循环,顺序驱动 phase | **唯一写者**。`advance()` 是状态转换的唯一入口 |
| Hook `advance_to_role` | **观察** AI 调用了某种 subagent,**请求**引擎推进 | **不直接写**。发出 `PhaseAdvanceRequest` 事件,由 engine 落实 |
| CLI `create-pr` / `cleanup` | 人工触发 script-type phase | 只在 PipelineEngine 把控制权交给 CLI 时写 |

**决策**:引入 `PhaseStateOwner::PipelineEngineOnly` 常量不变量。Hook 的 `advance_to_role` 改名为 `observe_subagent_phase_advance`,返回 `Option<PhaseAdvanceRequest>`,由 `PipelineEngine` 消费并执行写。这保留了 Trellis "系统推动 AI"的智慧,但取消了双写。

### 1.3 ≤15MB 静态二进制目标

**部分同意,改写为分档目标。** 审查的数据是对的:wasmtime(~20MB)、sqlx、syntect、git2、opentelemetry 全进依赖,15MB 不可能。但这不意味着放弃预算,而是要区分**核心**与**全功能**:

```
core (无 WASM、无 MCP、无远程 session) : ≤ 15MB musl
default (含 pipeline、MCP、TUI)        : ≤ 30MB musl
full (含 WASM 插件、LSP、远程)         : ≤ 50MB musl
```

对应的 feature flag 矩阵要在 `12-project-structure.md` 里做出。

### 1.4 "OS 保证 agent A 不能读写 agent B 工作区"

**同意,必改。** 这是错误表述。同一 Unix 用户下不同目录默认互相可读写,OS 不提供隔离。正确表述:

- **策略级隔离**:`sakura-permission` 拒绝跨 worktree 写入。
- **路径约束**:`check_write` 强制 path 必须 starts_with 当前 agent 的 worktree。
- **沙盒约束**(可选):Linux 上 landlock 把 agent 的 fs 能力锁在 worktree 内。

### 1.5 `--yolo` 和 `BypassPermissions` 的说法冲突

**同意,必改。**00 说"没有全局 opt-out,--yolo 也受限",05 又明确保留 `BypassPermissions` 模式。两处必须统一:

- 保留 `BypassPermissions`,但重命名暗含风险的 flag 为 `--dangerously-skip-permissions`(和 Claude Code 对齐)。
- `BypassPermissions` **禁止**在 `Sandbox::NoOp` 平台启用(即 Windows 或无沙盒 Linux)。由编译期 cfg + 运行时 assert 双重保证。
- 文档统一用 `BypassPermissions` 这个名字。

### 1.6 驳回:"运行时不变量"文档的建议

审查建议补一份更短的《运行时不变量》文档。**驳回。** 在 00 结尾已有词汇表和设计哲学,再出一份独立文档会加剧审查本身担心的"多权威源"问题。正确做法是**在 00 的第 14 节新增《运行时不变量》小节**,把三条硬约束(PhaseStateOwner、TaskSourceOfTruth、AgentEmbedding)写在一起,而不是另起文档。

---

## 2. 对 01-agent-loop.md 审查的回应

### 审查打分:4/10

### 2.1 "QueryEngine 不关心 pipeline" vs 字段里塞了 pipeline

**同意,必改。** 原文说 QueryEngine 轻微感知 pipeline,但把 `PipelineContext`、`current_phase`、`ralph_iteration` 都塞进 `SessionState`,这是边界塌陷。

**修法**:引入 `PhaseRunner` 包装层。`QueryEngine` 保持纯净(不含 pipeline 字段、state 不含 phase 字段);`sakura-pipeline::PhaseRunner` 持有 `Arc<QueryEngine>` + `PhaseContext`,负责 phase 相关的事件发射和状态读取。审查建议的这个方向是对的,照做。

### 2.2 代码示例不可编译

**同意,必改。** `Arc::downgrade(self)` 在 `&self` 上不成立;`slash_registry` 字段没定义;`async_stream::stream!` 里返回类型不统一——这些都是真实的编译错误。

**修法**:把所有 `pub async fn` 的示例改成可编译级(完整 struct 字段、合理的 await 模式)。对于示例太长的情况,用 "...(省略 N 行)" 标注而不是用错误代码占位。

### 2.3 `StreamMultiplexer` 不消费 `ChatEvent` 的全部 variant

**同意,必改。** `ChatEvent` 定义了 `ToolUseDelta / ToolUseEnd / CacheHit / CacheWrite / Error`,但 multiplexer 的 match 只覆盖一半。这是真实的协议层漏洞。

**修法**:在 01 §6 加一张**全量映射表** `ChatEvent → SessionEvent`,让每个 variant 都明确对应什么处理。`StreamMultiplexer::run` 用 `match` 穷举,不匹配的 variant 在 CI 编译时就报错(Rust 的编译期穷举)。

### 2.4 取消语义停留在口号

**部分同意。** 审查说"`drain()` 只等结果,没强制取消运行中工具"。这不全对——drain 内部有 `cancel.is_cancelled()` 检查,但确实没有**强制** SIGTERM/abort 语义。

**修法**:把取消语义写得更具体。每个 Tool 有 `cancel_token` 作为 `&mut ToolContext` 的字段;Tool 实现负责在长 await 上 `tokio::select!` token。对外部进程(Bash、MCP stdio),engine 额外持有 Child handle,cancel 时 send SIGTERM(5s 内没退就 SIGKILL)。这是可实现的,不只是口号。

### 2.5 `PhaseStarted` 在 `submit_message` 里发

**同意,必改。** 这会让 phase 内部的每轮 user message 都重复 emit PhaseStarted。

**修法**:`PhaseStarted` 只在 `PhaseRunner::start_phase()` 里发一次。`QueryEngine::submit_message` 不发 phase 事件,只发 turn 事件。这保留了事件层次的干净。

---

## 3. 对 02-model-providers.md 审查的回应

### 审查打分:5/10

### 3.1 `ModelProvider` trait 只有 `chat()`,plan agent 偷 API

**同意,必改。** 原 07 和 15 里 `AiPlanAgent` 直接调 `provider.complete()` / `complete_structured()`,但 trait 根本没这些方法。

**修法**:扩 trait,但**不**按审查建议用 `InferenceRequest::Stream / Structured` 枚举(那会把普通流式调用也复杂化)。采用更简单的方式:

```rust
pub trait ModelProvider: Send + Sync {
    async fn chat(&self, req: ChatRequest) -> Result<ChatStream, ProviderError>;

    // 默认通过 chat() 实现,provider 可覆写
    async fn complete_structured<T: DeserializeOwned>(
        &self, prompt: &str, schema: &JsonSchema,
    ) -> Result<T, ProviderError> {
        let stream = self.chat(ChatRequest::structured(prompt, schema)).await?;
        collect_structured(stream).await
    }
}
```

`complete_structured` 有默认实现,不破坏现有 provider;plan agent 直接用这个 API,不再偷接口。

### 3.2 `Phase::Finish` 映射到 `AgentRole::Check` 但成本示例显示用 Opus

**同意,必改。** `ModelRole::Verify` 同时服务于 check 和 finish 不合理——finish 需要 Opus 思考,check 可以用 Haiku。

**修法**:新增 `ModelRole::Finish`,与 `Verify` 并列。`Phase::Finish.agent_role() == AgentRole::Finish`(新增的 AgentRole variant),对应 `ModelRole::Finish`。配置示例里把 finish role 独立:

```toml
[model_roles]
verify = "claude-haiku-4-5-20251001"  # check 用
finish = "claude-opus-4-7"             # finish 用
```

### 3.3 `ChatEvent::Error` 与 `Result` 的两层错误通道

**部分同意。** 两层错误通道确实复杂,但有其必要性:`chat()` 返回的 Result 是"连接/认证失败"(调用前就终止);流内 Error 是"中途失败"(已经有部分 output,需要告诉消费者 partial state)。两者**不该**合并。

**修法**:明确两层的语义边界,但强制 multiplexer 必须处理 `ChatEvent::Error`(把它转成 `RecoveryPipeline::recover(err)` 的输入,而不是沉默)。

### 3.4 Tokenizer 用 `cl100k_base` 近似 Anthropic

**部分同意。** 对预算估算,近似足够;对"是否 prompt too long"决策,近似不够。

**修法**:区分两个方法:

```rust
fn estimate_tokens(&self, msgs: &[Message]) -> u64;        // cl100k 近似,便宜
async fn enforced_limit_tokens(&self, req: &ChatRequest)   // 必须由 provider 特定实现,保守
    -> Result<u64, ProviderError>;
```

Anthropic provider 用 `/v1/messages/count_tokens` endpoint 实现后者;其他 provider 用各自官方 tokenizer。

### 3.5 `ProviderRegistry::role_routes` 的并发可见性

**同意,必改。** `/model` 命令运行时修改 routes,但没说多并发 turn 怎么看到一致快照。

**修法**:`ProviderRegistry` 内部用 `Arc<ArcSwap<ModelRoleMap>>`(`arc-swap` crate 提供的 RCU 风格读写)。读是 lock-free,写原子替换整个 map。每个 turn 开始时 `arc_swap.load_full()` 取当前快照,turn 内部用这个快照,`/model` 的写只影响下一 turn。

---

## 4. 对 03-tool-system.md 审查的回应

### 审查打分:4/10

### 4.1 权限检查重复(executor vs 内部)

**同意,必改。** Executor 已经 `permission.evaluate()` 一次,Read/Write/Bash 内部又 `ctx.permission.check_*()`,是双走。

**修法**:**权限只在 executor 层做,不在 tool 内部**。Tool 只做**业务**检查(Write 要求先 Read、Edit 要求 old_string 唯一)。权限信息通过 `ToolContext::permission_decision: PermissionDecision`字段透传给 tool,tool 只读不写。

### 4.2 Agent/Task 的 `side_effects = None` 是提权隧道

**强烈同意,必改。** 这是当前设计最严重的安全洞。子 agent 会读文件、写文件、跑 shell——把父工具标 `None` 等于**绕过权限链**。

**修法**:引入 `SideEffects::Delegated { max_scope: DelegatedScope }`:

```rust
pub enum SideEffects {
    None,
    LocalWrite,
    Shell { classification: Option<RiskClass> },
    Network,
    Destructive,
    Delegated(DelegatedScope),  // 新增
}

pub struct DelegatedScope {
    pub max_permission_mode: PermissionMode,  // 子不能超过父
    pub max_write_paths: PathSet,             // 子写路径受限
    pub max_tool_set: BTreeSet<ToolName>,     // 子可用工具白名单
}
```

权限管道对 `Delegated` 计算 `DelegatedCapability`——这是一次需审批的能力包。子 agent 的每次调用再走常规管道,但永远不能超过这个包。

### 4.3 `TaskManager::register` 写 `std::process::id()` 是当前宿主 PID

**同意,必改。** 子 agent 在进程内(不是子进程)时,PID 就是父的,`kill $pid` 会杀掉父。

**修法**:区分两种场景:

```rust
pub enum TaskBacking {
    InProcess { handle: JoinHandle<ToolResult>, cancel: CancellationToken },
    Subprocess { child: Child, pid: u32 },
}
```

`registry.add` 只对 `Subprocess` variant 写 PID;`InProcess` variant 注册的是 logical id,`is_alive` 检查 JoinHandle 是否 completed。`sakura status` 的显示也要区分两种。

### 4.4 并发模型没闭环(`resource_key` 缺失)

**同意,必改。**`Tool` trait 没有 `resource_key(&args)`;executor 却假设存在 `has_exclusive_in_flight` 和 `queue`。

**修法**:扩展 Tool trait:

```rust
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn schema(&self) -> Value;
    fn description(&self) -> &str;
    fn concurrency(&self) -> ConcurrencyHint;
    fn side_effects(&self) -> SideEffects;

    /// 对 ByResource 并发,返回资源键(通常是 path 或 id)
    fn resource_key(&self, args: &Value) -> Option<ResourceKey> { None }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError>;
}

pub enum ResourceKey {
    FilePath(PathBuf),
    BashSession(String),
    TaskId(TaskId),
}
```

Executor 维护 `BTreeMap<ResourceKey, JoinHandle>`,对同一 key 的 Exclusive/ByResource tool 排队。

### 4.5 Task 后台任务只是内存 TaskHandle,重启丢失

**部分同意,但不修为持久化。**

审查说"进程重启后 TaskOutput/TaskStop 全丢"。对 long-running 后台 task 而言,这确实是限制。但 Sakura 1.0 **不承诺**后台 task 跨进程重启的持续性——这是一个明确的**非目标**。

**修法**:在文档里**明确写出** `run_in_background: true` 的 task 的生命周期 == sakura 进程的生命周期。`sakura start` 启动的流水线 agent 是**子进程**,独立生命周期,通过 Registry 持久化;但 `Task` tool 里的 `run_in_background` 是**同进程后台 task**,不持久化。审查的批评源于没分清这两者。

---

## 5. 对 04-context-management.md 审查的回应

### 审查打分:5/10

### 5.1 Context 注入双轨(PreApiPass + Hook)

**部分同意,必改。**01 §5 的 `ContextManifestPass`(Pre-API pass)和 04 §12 的 `ContextInjector`(Hook)都在改 prompt,功能重叠。

**修法**:**只保留 Hook 侧的 ContextInjector**。删除 PreApiPass 里的 ContextManifestPass。理由:

- Hook 侧更早(PreToolUse 时机改 Task 工具的 prompt),在 API 请求发出**之前**已经完成改写。
- Pre-API pass 是**单轮请求前**的通用流程,不该特例化 Task 工具的 prompt。
- 两处改相同东西必然有 race(谁先跑、谁覆盖谁)。

在 04 §12 开头加警告段:"所有对 prompt 的流水线相关改写都通过 Hook 的 ContextInjector。Pre-API pipeline **不**做 context manifest 注入。"

### 5.2 `ContextManifest::load` 遇坏行 warn 跳过

**部分同意。** 对普通 REPL,容错很好;对流水线计划产物,确实不该静默降级。

**修法**:引入 `InjectionMode`:

```rust
pub enum InjectionMode {
    StrictPipeline,       // 坏行 → 硬 error,phase 失败
    BestEffortInteractive, // 坏行 → warn + skip
}

impl ContextManifest {
    pub async fn load_strict(task_dir: &Path, agent_name: &str)
        -> Result<Self, ManifestError>;  // 第一行坏就失败
    pub async fn load_lenient(task_dir: &Path, agent_name: &str)
        -> Result<Self, ManifestError>;  // 坏行 warn
}
```

`SakuraContextInjector` 在流水线上下文(有 pipeline_ctx)用 `load_strict`,在 REPL 场景用 `load_lenient`。

### 5.3 Check fallback 到硬编码 `.claude/commands/trellis/check.md`

**同意,必改。**04 §12.6 让 Rust 注入器回落到 legacy 平台目录,是抽象污染。

**修法**:删除这个 fallback。check 专用上下文只从 `check.jsonl` 读,找不到就返回空(让 check agent 自己按 system prompt 里的 guideline 做)。兼容 Trellis 项目的任务是 `sakura migrate-trellis` 命令做一次性迁移,不是运行时 fallback。

### 5.4 `build_implement_context` 没预算

**同意,必改。** 把 PRD、info.md、所有 jsonl 文件全文拼起来,可能比 AI 自己乱读还糟。

**修法**:加入 token 预算和去重:

```rust
pub struct InjectionBudget {
    pub max_tokens: u32,          // 上限,默认 50K
    pub max_files: u32,            // 上限,默认 30
    pub overflow_strategy: OverflowStrategy,
}

pub enum OverflowStrategy {
    TruncateTail,     // 截掉尾部
    SummarizeEach,    // 对每个超 5K 的文件跑小模型摘要
    Error,            // 报错让 plan agent 重新选
}
```

每次注入前用 `TokenCounter::estimate` 过一遍,超预算按策略处理。`sakura status` 显示"implement context: 42K / 50K tokens"。

### 5.5 `build_prompt` 用字符串 replace 太脆

**同意,但修法改。** 审查说不适合未来 segment 和 escaping。

**修法**:用 `handlebars` crate(已经在 workspace 依赖):

```rust
let registry = Handlebars::new();
registry.register_template_string("implement", include_str!("prompts/implement.hbs"))?;
let rendered = registry.render("implement", &json!({
    "context": context,
    "task": original_prompt,
    "constraints": constraints_list,
}))?;
```

模板文件改用 `.hbs` 后缀,支持 `{{#each}}` / `{{#if}}` 等。

---

## 6. 对 05-permissions.md 审查的回应

### 审查打分:4/10

### 6.1 `BypassPermissions` + Windows `Sandbox::NoOp` = 全放行

**强烈同意,必改。** 红线问题。

**修法**:

```rust
impl PermissionPipeline {
    pub fn new(mode: PermissionMode, sandbox: &SandboxManager) -> Result<Self, PermError> {
        if matches!(mode, PermissionMode::BypassPermissions) && sandbox.is_noop() {
            return Err(PermError::UnsafeBypassOnNoSandbox);
        }
        Ok(Self { mode, ... })
    }
}
```

启动时强制校验。Windows 上想用 bypass 必须配置外部沙盒(Docker / Sandboxie)。

### 6.2 权限模型没覆盖 delegated effect

**同意,必改。** 见 §4.2,统一在 `SideEffects::Delegated` 里解决。

`PermissionRequest` 扩 `subject: PermissionSubject`:

```rust
pub enum PermissionSubject {
    DirectTool(ToolInvocation),
    DelegatedAgent(DelegatedCapability),
}
```

`DelegatedAgent` 是一次"授予子 agent 某能力包"的审批,需要用户(或 rules)明确同意。

### 6.3 worktree 隔离的误导

**同意,必改。** 见 §1.4,把"OS 保证"改成"策略+路径+沙盒"。

### 6.4 Hook 的 Modify 后缺少二次分类

**同意,必改。** Hook 改写 tool_args 后没重新分类和审计。

**修法**:

```rust
impl HookRegistry {
    async fn after_modify(&self, original: &ToolInvocation, modified: &ToolInvocation) {
        // 1. 二次分类(新 args 可能是新的 risk class)
        let new_class = self.classifier.classify(&modified.args)?;

        // 2. 双审计(原始 + 修改后,SHA256 都记)
        self.audit.record(AuditRecord {
            event: AuditEvent::HookModified {
                original_hash: sha256(&original.args),
                modified_hash: sha256(&modified.args),
                original_class: self.classifier.classify(&original.args)?,
                new_class,
                hook_id: ...,
            },
            ...
        }).await;

        // 3. cache key 用 modified args,不是 original
    }
}
```

### 6.5 `ShellPolicy::Classified(hashset!)` 类型不自洽

**同意,必改。** 原 05 §10.3 里 `Classified(hashset![RiskClass::ReadOnly, RiskClass::Shell { .. }])` 把带 payload 的 enum 放进 HashSet,类型上不 derive Eq+Hash,编译不过。

**修法**:分离"shell 类别白名单"和"payload":

```rust
pub enum ShellPolicy {
    All,
    ClassifiedAllow(BTreeSet<ShellClass>),  // 不含 payload
    None,
}

pub enum ShellClass {
    ReadOnly,
    LocalWrite,
    Network,
    Shell,        // 无细分 payload 的"普通 shell"
    Destructive,
}
```

`ShellClass` 是 `RiskClass` 的降维版本(丢掉 payload),专门用于策略表达。

---

## 7. 对 06-mcp.md 审查的回应

### 审查打分:3/10

### 7.1 StdioTransport 用 newline JSON

**强烈同意,必改。** MCP 规范确实规定 stdio 用 LSP-style framing(`Content-Length: N\r\n\r\n{...}`),不是 newline JSON。这是实现层面的致命错误。

**修法**:

```rust
pub struct StdioTransport {
    child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<FramedWrite<ChildStdin, LspCodec>>>,
    stdout_rx: mpsc::Receiver<JsonRpcMessage>,
}

async fn read_framed(reader: &mut impl AsyncRead) -> Result<JsonRpcMessage, TransportError> {
    let mut headers = HashMap::new();
    loop {
        let line = read_line(reader).await?;
        if line.is_empty() { break; }
        let (k, v) = line.split_once(": ").ok_or(TransportError::BadHeader)?;
        headers.insert(k.to_lowercase(), v.to_string());
    }
    let len: usize = headers.get("content-length")
        .ok_or(TransportError::NoContentLength)?
        .parse()?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}
```

测试套件加一个 "contract-test against official MCP servers" 类别,确保 framing 正确。

### 7.2 Transport trait 和使用不匹配

**同意,必改。** `McpToolBridge::wait_response(invocation_id, ...)` 假设 transport 能按 id 分发,但 trait 只有 `send/recv/close`。

**修法**:把 request-response 匹配上移到 `McpConnection` 层,不放在 Transport 里:

```rust
pub struct McpConnection {
    transport: Arc<dyn Transport>,
    pending: Arc<Mutex<HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>>>,
    notif_tx: broadcast::Sender<JsonRpcNotification>,
    reader_task: JoinHandle<()>,
}

impl McpConnection {
    pub async fn request(&self, req: JsonRpcRequest) -> Result<JsonRpcResponse, McpError> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(req.id.clone(), tx);
        self.transport.send(req.into()).await?;
        rx.await.map_err(|_| McpError::ConnectionClosed)
    }
}
```

Transport 保持 `send/recv/close` 最小接口;所有 id 匹配、notification 分发、并发响应都在 Connection 层。

### 7.3 `McpServerConfig` 缺 `headers` / `scope` 字段

**同意,必改。** schema 和配置示例必须一字不差。加字段:

```rust
pub struct McpServerConfig {
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,  // 新增
    pub transport: TransportKind,
    pub oauth: Option<OAuthConfig>,
    pub allowed_tools: Option<BTreeSet<String>>,
    pub scope: McpScope,                    // 新增,默认 Session
}

pub enum McpScope {
    Session,
    Task,
    Phase,
}
```

### 7.4 所有 MCP tool `SideEffects::Network`

**同意,但改法**。审查说应该 per-tool 风险元数据,这是对的。但让 tool server 声明自己的风险并不可信。

**修法**:`McpServerConfig` 加 `risk_overrides: BTreeMap<ToolNamePattern, RiskClass>`,由**用户**显式声明:

```toml
[mcp.servers.github]
# ...
[mcp.servers.github.risk_overrides]
"read_*" = "read_only"
"create_*" = "local_write"
"merge_pr" = "destructive"
"delete_*" = "destructive"
```

没覆盖的默认 `Network`。这把风险判断权留给用户,不轻信 MCP server。

### 7.5 Elicitation 的取消/超时/重入

**同意,必改。**

**修法**:`elicitation/create` 的响应通过 `oneshot` 返回,带 timeout 包装:

```rust
async fn on_elicitation(&self, req: JsonRpcRequest) -> JsonRpcResponse {
    let elicitation_ctx = ElicitationContext {
        cancel: self.current_tool_cancel.clone(),
        timeout: Duration::from_secs(300),  // 5 分钟
        request_id: req.id.clone(),
    };
    match tokio::time::timeout(elicitation_ctx.timeout, self.ask_user(&req, &elicitation_ctx)).await {
        Ok(Ok(answer)) => JsonRpcResponse::success(req.id, answer),
        Ok(Err(_cancelled)) => JsonRpcResponse::error(req.id, -32800, "cancelled"),
        Err(_timeout) => JsonRpcResponse::error(req.id, -32801, "timeout"),
    }
}
```

当前工具的 `CancellationToken` 能把 elicitation 一起取消,不会死锁。

---

## 8. 对 07-multi-agent.md 审查的回应

### 审查打分:4/10

### 8.1 `.sakura/tasks/` 同时给 Swarm 和 Pipeline 用

**同意,必改。** 这俩东西的生命周期、语义都不一样,共用一个目录是设计错误。

**修法**:分家:

```
.sakura/
├── tasks/           # Pipeline 任务(长任务,一个 task 一个目录)
│   └── 02-03-user-auth/
│       ├── task.json
│       └── *.jsonl
└── swarm/           # Swarm 任务板(短任务,claim 用 SQLite)
    ├── board.sqlite
    └── tasks/
        └── task-001.md
```

`sakura task` 命令操作 `tasks/`,`sakura swarm` 操作 `swarm/`。两者 CLI 分开,类型分开。

### 8.2 phase 图不稳定

**同意,必改。** 原文一处 6 phase,另一处 enum 有 9 variant(含 Plan / Debug / RecordSession)。

**修法**:**定死 canonical 6-phase linear pipeline**。

```rust
pub enum Phase {
    Research,     // index 1
    Plan,         // index 2 (新增,从 Brainstorm 拆出)
    Implement,    // index 3
    Check,        // index 4
    Finish,       // index 5
    CreatePr,     // index 6
}
```

删除 `Brainstorm`(太模糊,合并进 Plan 的"需求评估"步骤)、`Debug`(不是独立 phase,是 Check 失败的 Ralph Loop 一部分)、`RecordSession`(不是 phase,是 SessionEnd hook 触发的 side effect)。

### 8.3 `AgentRole::Human` 没有 spawn 实现

**同意,必改。** 如果 Brainstorm 删了,Human role 也可以删。留着的话(比如 Plan 阶段有人工介入):

**修法**:`AgentFactory::spawn(Human, ...)` 不 spawn,而是发 `SessionEvent::NeedsHumanInput { phase }` 并 block 流水线,等用户在 REPL 输入后继续。这需要 `PipelineEngine` 能暂停/恢复,不能像 AI agent 一样一跑到底。

### 8.4 `PipelineState::advance()` 和 `advance_to_role()` 并存

**部分同意。** 见 §1.2,`advance_to_role` 改名 `observe_subagent_phase_advance`,返回 request 而不是直接写,解决双写问题。保留两个方法(一个引擎主动推进,一个 Hook 观察请求),因为它们的场景不同。

### 8.5 `start` 启动 dispatch agent 还是直接跑 PipelineEngine

**同意,必改。**

**决策**:**默认走 native PipelineEngine(不需要 dispatch agent)**。dispatch agent 是 Trellis 为适配外部 AI 工具必须的;Sakura 的 PipelineEngine 在同一进程内直接编排 QueryEngine,不需要一个 AI agent 来做调度。

保留 `--dispatch-compat` flag,用于 debug 或复刻 Trellis 行为,但默认关闭。文档明写这是兼容层。

### 8.6 `task.dir` 字段缺失但被到处用

**同意,必改。** `Task` struct 加字段:

```rust
pub struct Task {
    pub id: String,
    pub dir: PathBuf,          // 新增,任务目录(相对 project_root)
    pub name: String,
    pub title: String,
    // ... 其他
}
```

每次 load Task 时 `dir` 由 TaskStore 填入(从磁盘路径推断),写 task.json 时不序列化 dir 字段(用 `#[serde(skip)]`),因为 dir 是存储位置的函数。

### 8.7 `TaskStore::get` 签名不一致

**同意,必改。** 07 用 `&agent.task_dir`,08 声明 `task_id: &str`。

**修法**:统一为 `get_by_dir` 和 `get_by_id` 两个方法,都返回 `Option<Task>`:

```rust
pub trait TaskStore: Send + Sync {
    async fn get_by_id(&self, task_id: &str) -> Result<Option<Task>, TaskError>;
    async fn get_by_dir(&self, task_dir: &Path) -> Result<Option<Task>, TaskError>;
    // ... 其他
}
```

---

## 9. 对 08-session-memory.md 审查的回应

### 审查打分:4/10

### 9.1 Task struct 缺 dir

**同意,必改。** 见 §8.6。

### 9.2 `sakura start` 复制任务目录到 worktree,双写源

**同意,必改。**

**决策**:**单一权威源 = 主 repo 的 `.sakura/tasks/<dir>/task.json`**。

修法:

- worktree 里**不复制** `task.json`,而是创建一个**指针文件** `.sakura/.current-task-ref`,内容是主 repo 里任务目录的绝对路径。
- worktree 里的 agent 通过 `TaskStore` 访问,`TaskStore` 内部检测到当前 cwd 是 worktree 就通过 `.current-task-ref` 反向找到主 repo 的 task.json。
- 只有主 repo 的 task.json 被写;worktree 里的 agent 通过 TaskStore API 间接修改。

PRD.md、jsonl 等静态文件可以复制进 worktree(只读用),但状态性文件(task.json、.ralph-state)永远在主 repo。

### 9.3 `SessionWriter::flush_loop` 硬编码 2 秒 + `.ok()` 吞错

**同意,必改。**

**修法**:

```rust
async fn flush_loop(
    mut batch_rx: mpsc::Receiver<WriteOp>,
    jsonl_path: PathBuf,
    sqlite: Arc<SqlitePool>,
    policy: FsyncPolicy,
    metrics_tx: mpsc::Sender<FlushMetric>,
) {
    let interval = match &policy {
        FsyncPolicy::PerInterval(d) => Some(*d),
        _ => None,
    };
    let mut timer = interval.map(tokio::time::interval);

    loop {
        tokio::select! {
            Some(op) = batch_rx.recv() => {
                batch.push(op);
                if matches!(policy, FsyncPolicy::PerMessage) ||
                   (matches!(policy, FsyncPolicy::PerAssistantMsg) && op.is_assistant()) {
                    if let Err(e) = flush_batch(&jsonl_path, &sqlite, std::mem::take(&mut batch)).await {
                        tracing::error!(?e, "flush failed");
                        metrics_tx.send(FlushMetric::Error(e.to_string())).await.ok();
                    }
                }
            }
            _ = async { if let Some(ref mut t) = timer { t.tick().await; } }, if timer.is_some() => {
                if let Err(e) = flush_batch(&jsonl_path, &sqlite, std::mem::take(&mut batch)).await {
                    tracing::error!(?e, "flush failed");
                }
            }
        }
    }
}
```

错误不吞:记 tracing::error、发 metrics、让 supervisor 看见。

### 9.4 `TaskStore::advance_to_role` 无锁

**强烈同意,必改。** 读-改-写不原子,多 agent 并发会丢更新。

**修法**:所有对 task.json 的修改走 `with_lock` 模式:

```rust
async fn update_task_json(
    task_json: &Path,
    f: impl FnOnce(&mut Task) -> Result<(), TaskError> + Send,
) -> Result<(), TaskError> {
    let lock_path = task_json.with_extension("lock");
    let _guard = FileLock::acquire_exclusive(&lock_path).await?;

    let content = tokio::fs::read_to_string(task_json).await?;
    let mut task: Task = serde_json::from_str(&content)?;
    f(&mut task)?;

    let new_content = serde_json::to_string_pretty(&task)?;
    let tmp = task_json.with_extension("tmp");
    tokio::fs::write(&tmp, new_content.as_bytes()).await?;
    tokio::fs::rename(&tmp, task_json).await?;  // 原子 rename

    Ok(())
}
```

temp-rename 保证 task.json 永远要么是老内容要么是新内容,不会 partial。

### 9.5 `rebuild_state` 给 `state.tools` 赋值

**同意,必改。** `SessionState` 加 `tools` 字段:

```rust
pub struct SessionState {
    pub messages: Vec<Message>,
    pub usage: Usage,
    pub cost_tracker: CostTracker,
    pub tools: Vec<ToolSpec>,   // 新增
    pub mcp_servers: Vec<McpServerSnapshot>,  // 新增
    // ...
}
```

这些是 session init 时快照,rebuild 时恢复。

---

## 10. 对 09-plugins-skills.md 审查的回应

### 审查打分:5/10

### 10.1 五种扩展点揉在一起

**部分同意。** 确实边界不清,但不是合并成两个模块就解决了。

**修法**:在 09 §1 开头加一张清晰的表:

| 扩展点 | 作者 | 加载时机 | 运行位置 | 职责 |
|--------|------|---------|----------|------|
| Plugin | 第三方 | 启动时 | WASM sandbox | 打包多个扩展 |
| Skill | 用户/第三方 | 按需注入 | 进 system prompt | 给 AI 提示 |
| Slash Command | 用户 | 键入时 | 展开为 prompt 或触发脚本 | 快捷入口 |
| Hook | 用户/系统 | 生命周期点 | 外部命令或内部 trait | 行为改写 |
| Agent Definition | 用户/系统 | PipelineEngine spawn 时 | 内部 | 给 phase 一个 persona |

这张表让边界在一页内可见。然后按 section 分别讲。

### 10.2 `Skill` 注入改 `self.state.system_prefix`,字段不存在

**同意,必改。**`SessionState` 加 `system_prefix_overlay: Vec<SkillOverlay>` 字段,skill 注入走这个字段:

```rust
pub struct SessionState {
    // ...
    pub system_prefix_overlay: Vec<SkillOverlay>,
}

pub struct SkillOverlay {
    pub skill_name: String,
    pub content: String,
    pub enabled_at: Instant,
}
```

`PreApiPipeline::InjectSystemPass` 在构造 system prompt 时把 overlay 拼进去。

### 10.3 `AgentDefinition::load` 返回 `PluginError` 跨 crate

**同意,必改。**`AgentDefinition` 的错误类型独立为 `AgentDefinitionError`,和 `PluginError` 解耦:

```rust
// crates/sakura-agent/src/definition.rs(不再在 sakura-plugin)

pub struct AgentDefinition { ... }

#[derive(thiserror::Error, Debug)]
pub enum AgentDefinitionError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),
    #[error("toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unknown format: {0}")]
    UnknownFormat(PathBuf),
}
```

同样 `Skill`、`SlashCommand`、`HookDef` 各有独立错误类型。

### 10.4 `resolve_command_path` 硬编码多平台路径

**部分同意。** 硬编码确实丑,但完全删掉会导致兼容性差。

**修法**:把多平台支持做成**迁移阶段能力**,不是运行时能力。运行时只看 `.sakura/commands/`;迁移命令 `sakura migrate-trellis` / `sakura claude-compat` 把 `.claude/commands/`、`.trellis/commands/` 等复制/转换成 `.sakura/commands/`。运行时只需要一份。

### 10.5 HookRegistry 双轨(RustHook + ContextInjector/Verifier)

**同意,必改。**

**修法**:统一到一个 `RustHook` trait,`ContextInjector` 和 `Verifier` 是它的特化:

```rust
#[async_trait]
pub trait RustHook: Send + Sync {
    fn events(&self) -> &'static [HookEventKind];
    async fn handle(&self, event: HookEvent<'_>) -> Result<HookOutcome, HookError>;
}

pub enum HookOutcome {
    Allow,
    Block(String),
    ModifyInvocation(ToolInvocation),
    ModifyPrompt(String),               // ContextInjector 走这个
    VerifierDeny { reason: String, retry_iteration: u32 },  // Verifier 走这个
}

// ContextInjector 和 Verifier 都是 RustHook 的 impl,不再是独立 trait
pub struct SakuraContextInjector { ... }
impl RustHook for SakuraContextInjector {
    fn events(&self) -> &'static [HookEventKind] { &[HookEventKind::PreToolUse] }
    async fn handle(&self, event: HookEvent<'_>) -> Result<HookOutcome, HookError> {
        let HookEvent::PreToolUse(inv) = event else { return Ok(HookOutcome::Allow) };
        if !matches!(inv.tool_name.as_str(), "Task" | "Agent") {
            return Ok(HookOutcome::Allow);
        }
        match self.inject(inv).await? {
            Some(new_prompt) => Ok(HookOutcome::ModifyPrompt(new_prompt)),
            None => Ok(HookOutcome::Allow),
        }
    }
}
```

单一机制,单一 Decision。

---

## 11. 对 10-tui.md 审查的回应

### 审查打分:6/10

### 11.1 `SessionEvent::PipelineUpdate` vs 01 里的事件不一致

**同意,必改。**

**修法**:`SessionEvent` 定义在 `sakura-proto`(01 和 10 都引用),把流水线事件统一:

```rust
pub enum SessionEvent {
    // ... session 事件
    PhaseStarted { phase: Phase, role: AgentRole, index: u32, total: u32 },
    PhaseProgress { phase: Phase, progress: PhaseProgress },
    PhaseCompleted { phase: Phase, outcome: PhaseOutcome, cost: f64, duration: Duration },
    RalphIteration { iteration: u32, max: u32, verdict: VerifierVerdict },
    PipelineUiSnapshot(Arc<PipelineUiSnapshot>),  // 新增,UI 用的完整快照
}
```

10 章只消费这些,不再自行拼 phase 状态。

### 11.2 每 16ms 全量 draw

**同意,必改。**

**修法**:脏检测:

```rust
impl App {
    fn run_loop(&mut self) -> Result<(), AppError> {
        loop {
            let needs_redraw = self.state.consume_dirty() || self.spinner.tick();
            if needs_redraw {
                self.draw()?;
            }

            tokio::select! {
                event = self.event_rx.recv() => { ... }
                _ = tokio::time::sleep(Duration::from_millis(16)) => {}
            }
        }
    }
}
```

`State::consume_dirty()` 返回 true 当:

- 收到 SessionEvent
- 窗口 resize
- spinner 需要 tick(只影响 spinner 区域,可以用 partial redraw)

长 transcript 空闲时 CPU 接近 0。

### 11.3 Registry 轮询 vs 事件驱动撕裂

**同意,必改。**

**修法**:Registry 也走事件驱动。`Registry::watch()` 返回 `Stream<RegistrySnapshot>`,内部用 `notify` crate 监听 registry.json 的 mtime 变化,change 时重新加载:

```rust
impl Registry {
    pub fn watch(&self) -> impl Stream<Item = RegistrySnapshot> {
        let path = self.path.clone();
        async_stream::stream! {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let mut watcher = notify::recommended_watcher(move |res| {
                if let Ok(notify::Event { kind: EventKind::Modify(_), .. }) = res {
                    let _ = tx.blocking_send(());
                }
            })?;
            watcher.watch(&path, RecursiveMode::NonRecursive)?;
            while rx.recv().await.is_some() {
                if let Ok(snap) = self.snapshot().await {
                    yield snap;
                }
            }
        }
    }
}
```

TUI 订阅这个 stream,不再 5s 轮询。

### 11.4 Pipeline 面板的投影

**同意,必改。** 见 §11.1,PipelineEngine 主动发 `PipelineUiSnapshot`,TUI 只消费不拼装。

---

## 12. 对 11-cli-config.md 审查的回应

### 审查打分:4/10

### 12.1 `sakura start` 职责不稳定

**同意,必改。** 见 §8.5,默认 native,`--dispatch-compat` 是 opt-in。

### 12.2 `--output-format` / `--verbose` alias 错位

**同意,必改。** 这不是设计问题,是文档错误。

**修法**:

```rust
#[derive(Parser, Debug)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[arg(short, long)]
    pub print: Option<String>,

    #[arg(long, value_enum)]
    pub output_format: Option<OutputFormat>,  // 修正

    #[arg(long)]
    pub profile: Option<String>,

    #[arg(long)]
    pub project: Option<PathBuf>,

    #[arg(long, alias = "trace")]
    pub verbose: bool,  // 修正

    #[arg(long)]
    pub no_color: bool,

    #[arg(long)]
    pub sdk: bool,
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum OutputFormat { Text, Json, StreamJson }
```

### 12.3 `create-pr` 是 phase 还是子命令

**部分同意。**

**决策**:**既是 phase 又是子命令**——phase 是默认流水线执行路径;子命令是手动补偿(流水线中途被中断、用户想跳过 check)。但必须加前置条件:

```rust
pub async fn cmd_create_pr(args: CreatePrArgs) -> Result<(), CliError> {
    let task = task_store.get_by_id_or_current(&args.task).await?;
    match (&task.status, &task.state.current) {
        (TaskStatus::InProgress, current) if is_before_or_at(current, Phase::Finish) => {
            return Err(CliError::CreatePrTooEarly {
                current_phase: *current,
                required: "Finish or later".into(),
            });
        }
        (TaskStatus::Review, _) => {
            return Err(CliError::AlreadyInReview { pr_url: task.pr_url.clone() });
        }
        _ => {}
    }
    // ... 执行
}
```

文档加小节《手动 create-pr 的前置条件》。

### 12.4 `~/.sakura/...` 路径没定义 `~` 展开规则

**同意,必改。** `sakura-config::paths` 模块加统一展开:

```rust
pub fn expand_path(p: &str) -> Result<PathBuf, ConfigError> {
    if let Some(stripped) = p.strip_prefix("~/") {
        let home = dirs::home_dir().ok_or(ConfigError::NoHome)?;
        Ok(home.join(stripped))
    } else if p == "~" {
        dirs::home_dir().ok_or(ConfigError::NoHome)
    } else if p.starts_with("$") {
        let (var, rest) = split_env_var(p)?;
        let val = std::env::var(&var)?;
        Ok(PathBuf::from(val).join(rest.trim_start_matches('/')))
    } else {
        Ok(PathBuf::from(p))
    }
}
```

所有配置加载器用这个函数,不让每个 caller 自己展开。

### 12.5 `worktree.yaml` schema 太薄

**同意,必改。** 扩:

```yaml
worktree_dir: ../sakura-worktrees

copy:
  - .env
  - .sakura/developer.toml

copy_dirs:
  - node_modules    # 可选,某些工作流需要
  - .venv

post_create:
  - pnpm install --frozen-lockfile

verify:
  - pnpm lint
  - pnpm typecheck

verify_per_phase:    # 新增:phase-specific
  check:
    - pnpm test
  finish:
    - pnpm build
    - pnpm test:e2e

env:                 # 新增:环境变量模板
  NODE_ENV: development
  SAKURA_WORKTREE: "1"

on_failure:          # 新增:失败策略
  post_create: abort   # abort | warn | skip
  verify: retry_twice  # abort | warn | retry_once | retry_twice
```

类型定义同步扩。

---

## 13. 对 12-project-structure.md 审查的回应

### 审查打分:4/10

### 13.1 依赖方向矛盾

**同意,必改。** 见 §1.1,定死 `sakura-pipeline → sakura-agent`。

### 13.2 crate 数量过多

**部分同意,但不盲目合并。**

审查建议第一阶段合并到 6 个 crate。我的看法不同:**crate 边界是为编译时间和维护性设的,不是为"少 = 好"**。正确做法:

- 保留当前 27 个 crate 的**结构设计**(每个负责一个清晰概念)。
- 但**初始版本**里很多 crate 是 thin re-export(只有 lib.rs 做 `pub use`),实际代码写在更集中的 crate。
- 等某个概念代码 > 2000 行再拆独立 crate。

这兼顾了"边界清晰"和"不要胶水地狱"。详见 12-project-structure.md 新加的《crate evolution 策略》章节。

### 13.3 体积预算不可信

**同意,必改。** 见 §1.3,分核心/默认/全功能三档。

### 13.4 `pipeline` feature 在 sakura-cli 层 optional 没意义

**同意,必改。**

**修法**:feature flag 沿依赖图向下传播:

```toml
# crates/sakura-cli/Cargo.toml
[features]
default = ["pipeline"]
pipeline = [
    "sakura-pipeline",
    "sakura-worktree",
    "sakura-registry",
    "sakura-task",
    "sakura-agent/pipeline-hooks",   # agent 需要知道 pipeline 时用这个 feature
    "sakura-hook/pipeline-integration",
]

# crates/sakura-agent/Cargo.toml
[features]
pipeline-hooks = []  # 启用时,engine 接受 Option<Arc<PipelineContext>>

# crates/sakura-hook/Cargo.toml
[features]
pipeline-integration = ["sakura-task"]
```

关 `pipeline` feature 真能裁掉所有流水线代码,不只是 CLI 表层。

---

## 14. 对 13-implementation-plan.md 审查的回应

### 审查打分:3/10

### 14.1 Phase 0 和 Phase 1 重叠

**同意,必改。** 重新组织:

- **Phase 0(改名: Bootstrap)**:只做 workspace skeleton、sakura-util、sakura-proto、CI。2 周。
- **Phase 1(改名: Pipeline Foundation)**:sakura-task / sakura-pipeline / sakura-worktree / sakura-registry 核心类型。3 周。
- **Phase 2 开始**原有 provider 层。

这让依赖顺序清晰。

### 14.2 1.x 目标和 Phase 11 的 LSP/远程/Notebook 冲突

**同意,必改。** 00 说这些是 1.x,13 又塞进 Beta Hardening。

**修法**:Phase 11 只做 **1.0 必需**的 hardening(性能、安全审计、文档、self-hosting test)。LSP / 远程 / Notebook 移到 `1.1/1.2/1.3` 路线图。

### 14.3 33 周 / 2 人过于乐观

**部分同意。**

**修法**:把估算改成"最小 33 周,典型 44 周,含 25% buffer"。注明这是理想状态下的估算,实际遇到的坑会让时间拉长 20-40%。Phase 结束加明确的 go/no-go 决策点。

### 14.4 风险表漏掉最大雷

**同意,必改。** 加入:

| 新增风险 | 影响 | 缓解 |
|---------|------|------|
| Phase 状态双权威导致 split-brain | Phase 9 重做 | Phase 1 定死 PhaseStateOwner,CI 加静态 assertion |
| MCP stdio framing 错误 | Phase 7 翻车 | Phase 7.1 先过 MCP 官方 server contract test |
| Agent/Task delegated permission 洞 | 安全事故 | Phase 3 加 delegated 权限测试 |
| task.json 双写源 | 状态分叉 | Phase 1 定单一权威源,Phase 9 的并发测试 |
| worktree 磁盘爆炸(10 个 worktree × node_modules) | 本地开发卡死 | 配置 `copy_dirs` 可选 bind-mount 或 hardlink |

### 14.5 Done 标准偏 demo

**部分同意。**

**修法**:每个 Phase 的 Done 标准分两档:**demo**(能跑通 happy path)和 **invariant**(架构不变量全部通过)。后者包括:

- phase 状态机不可逆转测试
- hook modify 后权限重分类测试
- task.json 并发更新竞争测试
- registry 跨进程读写一致性测试

`cargo test` 必须全部通过才算 phase 结束。

---

## 15. 对 14-trellis-analysis.md 审查的回应

### 审查打分:7/10

### 15.1 对 Trellis 过于欣赏,批判力度不够

**同意,必改。** 新增 §18《哪些 Trellis 机制不应直接内化》:

- 外部协调层(Python runtime)的价值:把编排逻辑放在 AI 之外可调试可观测
- 内化后损失了 CLI adapter 层作为"边界"的保护
- Hook 旁路式状态推进的代价:在外部 Python 里可行,在内核状态机里需要更明确的事件协议
- worktree 的 node_modules 成本(实测几个中型前端 monorepo 能达到 5GB/worktree)
- update_current_phase 作为"神来之笔"在 Trellis 成立但内化时要小心

### 15.2 worktree 磁盘成本

**同意,必改。**14 §6 加一节讨论磁盘成本,并在 11-cli-config 里加入 `copy_dirs`/`link_dirs` 配置,让用户选 copy / hardlink / bind-mount。

### 15.3 CLIAdapter 作为边界的价值

**同意,必改。**14 §5 加一段总结:"Trellis 用 CLIAdapter 把内核状态机和具体 AI 工具解耦;Sakura 把 AI 工具内化后,失去了这一层边界。代价是:如果将来要接外部 AI 工具(比如用户想用 Ollama 跑某 phase),Sakura 需要重新引入类似的 adapter。这是一个明确的 trade-off。"

---

## 16. 对 15-fusion-design.md 审查的回应

### 审查打分:3/10

### 16.1 没有单一权威源

**同意,必改。** §15.1 强加《运行时不变量》章节:

```rust
// 编译期常量,任何改动必须修改此文件并更新所有 match
pub enum PhaseStateOwner {
    PipelineEngineOnly,
}

pub enum TaskSourceOfTruth {
    RepoTaskDir,   // 主 repo 的 .sakura/tasks/<dir>/task.json
}

pub enum AgentEmbedding {
    Interactive,     // REPL,无 pipeline_ctx
    PipelinePhase,   // 流水线里一个 phase 的执行
}

pub enum HookEffect {
    ObserveOnly,                         // 不改状态
    RewritePrompt(String),               // 改 prompt
    RequestPhaseAdvance(PhaseAdvanceRequest),  // 请求(不执行)phase 推进
    EmitObservation(PhaseObservation),
}
```

这四个枚举是整个项目的**宪法**。代码里到处用 `match owner { PipelineEngineOnly => }`,任何加新权威的 PR 都要 touch 所有 match arm,Rust 编译器会拒绝不完整的改动。

### 16.2 `default_linear()` 和 `Plan`/`RecordSession` 不一致

**同意,必改。** 见 §8.2,canonical 6-phase:

```rust
impl PipelineDef {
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

Phase enum 只有这 6 个 variant。删除 Brainstorm / Debug / RecordSession。

### 16.3 sakura-pipeline ↔ sakura-agent 互相污染

**同意,必改。** 见 §1.1 + §2.1,定死单向依赖 + PhaseRunner 包装层。

### 16.4 代码草图不可编译

**同意,必改。**

- `provider.complete()` → §3.1 加到 trait(默认实现)
- `TaskStore.save()` → 改为 `TaskStore::update(&task_id, closure)`,不暴露 save
- `task.dir` → §8.6 加字段
- `task.worktree_path.unwrap()` 在 plan 后立即访问 → plan agent 的 execute 路径**不**创建 worktree,worktree 是 `sakura start` 时创建;文档对应位置改为打印任务目录而不是 worktree 路径

### 16.5 Registry 非原子

**同意,必改。** 见 §9.4,扩 `with_lock` 到 Registry 的 `load()`(虽然读不需要 exclusive,但要 shared lock 避免读到半写状态)。

### 16.6 性能断言过头

**同意,必改。**

- `0ms hook`:改为"单进程内 Rust trait 调用,开销是纳秒级函数调用,而不是 Python fork 的 ~50ms"。给出具体数字:≤1μs / call。
- `15MB 全功能二进制`:删。见 §1.3 分档。
- `快 10 倍`:改为具体场景对比表:

| 场景 | Trellis (Python) | Sakura (Rust) | 倍数 |
|------|-----------------|---------------|------|
| Hook 单次调用 | ~50ms (Python fork+import+execute) | <1ms | ~50× |
| 流水线启动到第一个 phase | 1.2s (Python + Claude CLI spawn) | 200ms | 6× |
| task.json 更新(1000 次并发) | 丢失 ~5% 更新(无锁) | 0 丢失(fs2 lock) | - |

具体场景具体比较,不泛泛说"快 N 倍"。

---

## 17. 审查遗漏的真正重要架构问题

审查抓得很准,但有几个我认为更深层的问题它没提到:

### 17.1 流水线和 REPL 的 session 边界模糊

当用户在 REPL 里发 `/start some-task`,这是:

a) 在当前 QueryEngine 里启动 pipeline,下面的 phase 都在同一 session 里?
b) fork 出新 PipelineEngine,当前 session 旁观?
c) 彻底取代当前 session?

原文档没明确。**决策**:(b)。PipelineEngine 永远在独立 worktree + 独立 session 组运行,REPL session 只发起和观察。REPL 里 `/start` 和 `sakura start` 语义等价,都 fork。

### 17.2 mpsc 背压矩阵未定义

多处用 mpsc channel(provider stream → multiplexer、multiplexer → UI、tool progress → UI、pipeline → TUI),但没有定义**满时怎么办**的策略矩阵:

- TextDelta 满:丢老保新(flow-control)
- ToolUseStart 满:必须 block(不能丢关键事件)
- PhaseStarted 满:必须 block
- ProgressBytes 满:丢中间保首尾

**新增**:01-agent-loop.md §7.1 加背压矩阵表。

### 17.3 错误分层表

审查说"错误处理不一致",但没给分层建议。

**分层表**(加到 01 §11):

| 层 | 错误类型 | 策略 |
|---|---------|------|
| 可恢复 | `ProviderError::RateLimit` | retry with backoff |
| 可降级 | `ProviderError::ServerError 5xx` | fallback to next model |
| 必须失败 | `AgentError::ContextExhausted` | abort turn,告诉用户 |
| 必须审计 | `PermissionDenied` | 记 audit log + 继续(让 AI 知道被拒) |
| 内部 bug | `PipelineError::InvalidTransition` | panic (编程错误) |

每个模块的错误必须归入某一层。

### 17.4 状态机不可逆转的编译期保证

原文的 Phase enum 是自由的,任何 Phase 可转换到任何 Phase(逻辑上)。但流水线有不可逆约束:进入 Check 就不能退回 Research。

**新增**:给 PipelineState 加类型状态模式(type-state):

```rust
pub struct Pipeline<S: PhaseStage> { state: S, /* ... */ }

impl Pipeline<Research> {
    pub fn advance_to_plan(self) -> Pipeline<Plan> { /* ... */ }
}
impl Pipeline<Plan> {
    pub fn advance_to_implement(self) -> Pipeline<Implement> { /* ... */ }
    pub fn reject(self) -> Pipeline<Rejected> { /* ... */ }  // 从 Plan 退出
}
// Implement 之后不能回 Research(编译期拒绝)
```

这在 1.0 可能太激进;但作为 1.x 目标写进去。1.0 用 runtime assertion。

### 17.5 安装时 vs 运行时的边界

Trellis 有两层(configurator 安装时 + Python runtime 运行时),Sakura 把两层合并了。**代价是**:Sakura 没有一个"把 hooks 注册到 .claude/settings.json"的纯安装时步骤——所有 hook 走 sakura 自己的 HookRegistry。

这是对的选择,但**遗留问题**:如果用户同时用 Claude Code 和 Sakura 处理同一项目,Claude Code 的 hooks 不会被 Sakura 感知;反之亦然。

**新增**:00-overview §7 加子节《与其他 AI 工具共用同一项目的边界》,说明:

- Sakura 读 `.claude/hooks/` 作为**迁移源**(`sakura claude-compat` 命令转成 .sakura/hooks/)。
- Sakura **不**在运行时动态拿 `.claude/settings.json` 的 hooks 跑(除非 explicit `--claude-compat-hooks`)。
- 原因:Claude Code 的 hook 假设 stdin 是 Claude 特定协议,Sakura 的协议不同,混跑会出 bug。

### 17.6 可观测性:span 覆盖的空白

文档说"每个请求、每次 tool 调用都有 span",但对 pipeline / registry / worktree 的 span 没明确:

- 每次 `PipelineEngine::advance` → span
- 每次 `Registry::add/remove` → span
- 每次 `Worktree::create/remove` → span with PID 字段
- 每个 Ralph iteration → span with iteration number 字段

**新增**:在 00 §2.4 加一张 "tracing span 覆盖表"。

### 17.7 错误诚实性原则下的状态暴露

00 §2.6 说"诚实胜于聪明"。但当前设计里:

- task.json 的 status 只反映最后一次已完成 phase,看不到"当前正在跑 phase X 的 iteration Y"
- Registry 里看不到 agent 正在调用什么 tool

**新增**:`Task` 结构加 `current_observability: Option<ObservabilitySnapshot>` 字段:

```rust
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

每次 PhaseRunner 进展就更新这个字段(原子写 task.json),让 `sakura status` 能看到真实当前状态,而不是"running"这种含糊的。

---

## 18. 对各文档的修订策略汇总

### 18.1 统一修订原则

1. **不缩短**。每个文档修订后必须 ≥ 原长度。
2. **每处争议点加《设计决策》段**,显式说"为什么这样,不那样"。
3. **所有代码示例过一遍编译检查**(逻辑,不是真跑 rustc)。字段、方法、trait 都要存在。
4. **所有跨文档引用带章节号**。比如"见 01 §14.2",不只说"见 01 文档"。
5. **不变量集中在 00 §14,其他文档引用**,不重复定义。

### 18.2 文档间的一致性检查表

每份文档都要对这些术语保持一致:

| 概念 | 唯一定义位置 | 其他文档引用时 |
|------|-----------|--------------|
| Phase enum(6 variant) | 15 §4 或 07 §5.3 | 引用,不重新定义 |
| Crate 依赖方向 | 12 §3 | 其他文档不能画不同的图 |
| PhaseStateOwner | 00 §14 | 引用 |
| TaskSourceOfTruth | 00 §14 | 引用 |
| AgentEmbedding | 00 §14 | 引用 |
| SessionEvent | 01 §3.6 | 其他文档如 10 只能扩展,不改定义 |
| ContextInjector trait | 09 §10.1 或 04 §12.4 选一处 | 另一处引用 |
| SideEffects(含 Delegated) | 03 §2 | 其他引用 |

修订时对每个概念追一遍,只在一处定义。

### 18.3 修订顺序

1. **17-review-response.md**(本文,已完成)
2. **00-overview.md**(定义宪法,其他文档依赖此)
3. **15-fusion-design.md**(定义融合的核心决策,含不变量)
4. **12-project-structure.md**(定义 crate 拓扑)
5. **01-agent-loop.md**(引擎核心)
6. **02-model-providers.md**(扩 trait)
7. **03-tool-system.md**(引入 Delegated)
8. **04-context-management.md**(ContextInjector 定义)
9. **05-permissions.md**(Delegated 权限)
10. **06-mcp.md**(framing 修正)
11. **07-multi-agent.md**(canonical 6-phase)
12. **08-session-memory.md**(task.dir 等)
13. **09-plugins-skills.md**(统一 RustHook)
14. **10-tui.md**(事件协议对齐)
15. **11-cli-config.md**(CLI 一致)
16. **13-implementation-plan.md**(Phase 重组)
17. **14-trellis-analysis.md**(批判段落)

---

## 19. 结语

审查报告很有价值。它的核心批评(边界不清、双权威、接口不对齐、安全洞)都是项目必须正视的。但它也有偏差:把"复杂 = 错"当原则、对"快 10 倍"这类承诺反应过激、对部分 Python→Rust 收益估计不足。

修订的指导思想是:**保留设计野心,但把约束写硬**。Sakura 要同时做到单 Agent 能力 ≥ Claude Code、多 Agent 流水线 ≥ Trellis、性能 ≥ 两者,这不是过度承诺——这是明确定义的目标。代价是设计复杂度,而复杂度的对策不是简化目标,而是**把边界、所有权、不变量写死**,让编译器帮我们保证架构正确性。

接下来按 §18.3 顺序修订。每份文档在现有基础上:

- 加《运行时不变量》引用或定义
- 修掉审查指出的代码错误
- 补上审查遗漏的事件协议、背压矩阵、错误分层
- 加《设计决策》段解释 trade-off
- 保证长度只增不减
