# 16. Sakura Code 项目规划文档严格审查报告

基于 `docs/00-overview.md` 到 `docs/15-fusion-design.md` 的静态审查结论如下。

结论先说：这套文档不是“想法差”，而是“边界没收住”。好的地方很明显，但最危险的问题不是某个 crate 漏了一个方法，而是整套系统缺少单一权威源。你们同时想保留 Claude Code 风格的单轮 loop、Trellis 风格的外部编排、Hook 驱动的状态推进、以及 Rust 核心内联化后的低开销实现。结果是四套权力结构在同一张图里叠加，没有定死“谁说了算”。

---

## 00-overview.md

📊 评分：6/10

✅ 做得好的地方

- 目标、非目标、性能预算、安全姿态写得很清楚，产品边界不是糊的。
- 词汇表和兼容性章节有价值，至少让读者知道你们不是在做“Claude Code Rust 重写版”。
- 把 `Task`、`Worktree`、`Registry`、`Context Manifest` 明确成一等概念，这个方向对长任务 AI 编码是对的。

❌ 问题所在

- `4.1 Crate 拓扑` 把 `sakura-agent` 画成依赖 `sakura-pipeline`（`00-overview.md:169-172`），但 `01-agent-loop.md §14.2` 又说 “`sakura-pipeline` 依赖 `sakura-agent`，`sakura-agent` 不知道 pipeline 的存在”（`01-agent-loop.md:800-802`），`12-project-structure.md §3` 也给了另一版方向（`12-project-structure.md:225-238`）。这不是小偏差，这是架构主干互相打架。
- 流水线控制权没有定死。`00-overview.md §4.4` 同时出现 `PipelineEngine::run_to_completion`、dispatch agent、Hook 推进 phase 三种机制（`00-overview.md:303-328`）。如果 phase 状态既能被编排器推进，又能被 Hook 在 `Task` 调用时推进，最终一定出现“阶段前移但实际未完成”的假状态。
- `≤15 MB` 静态二进制目标过于乐观（`00-overview.md:20`）。后文引入 `wasmtime`、`sqlx`、`syntect`、`git2`、`opentelemetry`、多 provider、TUI、WASM SDK，`13-implementation-plan.md` 甚至承认 WASM runtime 自身就会带来 `~20MB` 风险（`13-implementation-plan.md:325`）。这个预算没有工程可信度。
- “OS 文件系统权限保证 agent A 不能读写 agent B 的工作区”（`00-overview.md:414`）是错误表述。同一 Unix 用户下的多个 worktree 默认共享文件权限。真正的隔离只能来自 permission/sandbox/path normalization，不是来自 OS 天然分权。
- `2.5` 说“没有全局 opt-out flag；`--yolo` 也有限制”（`00-overview.md:61`），但 `05-permissions.md` 明确保留 `BypassPermissions` 模式（`05-permissions.md:66-70`）。这两个说法至少需要统一命名和安全条件，不然就是文档层面的安全误导。

🔧 具体修改建议

- 先补一份比 `00-overview.md` 更短、但约束更硬的《运行时不变量》文档，只定义三件事：

```rust
enum PhaseStateOwner {
    PipelineEngineOnly,
}

enum TaskSourceOfTruth {
    RepoTaskDir,
}

enum AgentEmbedding {
    Interactive,
    PipelinePhase,
}
```

- 在总览里删掉不可信的体积承诺，改成阶段性目标：`core/no-plugin` 体积预算和 `all-features` 体积预算分开写。
- 把“OS 级隔离”改成“策略级隔离 + 路径约束 + 沙盒约束”，不要过度承诺。

⚠️ 风险点

- 如果 00 继续容忍多套权威结构并存，后面所有文档都会持续漂移。
- 如果 00 的体积和启动目标不重写，后续实现团队会被不可能 KPI 绑架，做出大量错误裁剪。

---

## 01-agent-loop.md

📊 评分：4/10

✅ 做得好的地方

- 把 loop 拆成 `Turn`、`StreamMultiplexer`、`StreamingToolExecutor`、`RecoveryPipeline`，比单个巨型函数健康。
- 对流式、中止、恢复路径的重视是对的。
- 明确把 `QueryEngine` 视为 session 执行单元，这一点有助于测试。

❌ 问题所在

- 你们一边说 “`QueryEngine` 不关心它是否在流水线里”（`01-agent-loop.md:19`），一边又把 `PipelineContext`、phase 事件、`ContextManifestPass`、`current_phase`、`ralph_iteration` 全塞进 `sakura-agent`（`01-agent-loop.md:123-133`, `194-197`, `463-467`）。这不是“轻微感知”，这是边界塌陷。
- `submit_message` / `run_session` 的草图根本不是可编译级设计：`QueryEngine` 字段里没有 `slash_registry`，`Arc::downgrade(self)` 用在 `&self` 上不成立，`async_stream::stream!` 内直接 `?` 但返回 `Stream<Item = SessionEvent>` 也不成立（`01-agent-loop.md:317-370`）。
- `StreamMultiplexer` 没有处理 `ChatEvent::ToolUseDelta`、`ToolUseEnd`、`CacheHit`、`CacheWrite`、`Error`（对比 `02-model-providers.md:159-170` 与 `01-agent-loop.md:499-525`）。也就是说 provider 协议层已经定义了更多事件，但 loop 消费端只吃一半。
- `PipelineEngine` 先 `advance()`，`ContextInjector` 又在 `Task`/`Agent` 的 `PreToolUse` 中 `advance_to_role()`（`01-agent-loop.md:588-592`）。这会把“调用了 check subagent”误当成“implement phase 已经完成并进入 check”。
- 取消语义吹得过满。文档说“从来不孤儿化 tokio 任务”，但 executor 的 `drain()` 只是等结果，没有强制取消运行中的工具；Hook runner 的取消逻辑也没有进入任何实际接口（`01-agent-loop.md:573-582`, `671-679`）。
- `PhaseStarted` 在 `submit_message()` 里发（`01-agent-loop.md:335-341`），意味着流水线 phase 内部如果有多轮用户/系统消息，会重复产生 phase start。事件语义不干净。

🔧 具体修改建议

- 保留 `QueryEngine` 纯 session，另做 `PhaseRunner` 包装流水线语义：

```rust
struct QueryEngine { /* 不包含 pipeline 字段 */ }

struct PhaseRunner {
    engine: Arc<QueryEngine>,
    phase_ctx: PhaseContext,
}
```

- `ChatEvent` 到 `SessionEvent` 的映射表必须完整列出，不允许 provider 事件“定义了但 loop 不消费”。
- phase 事件只能由 pipeline 层发，不要由普通 `submit_message()` 发。

⚠️ 风险点

- 当前设计做不到“可检视且确定”。因为同一个运行轨迹的 phase 状态可能被两套机制更新。
- 如果按本文实现，单元测试也许能绿，但集成测试会被事件漂移和状态前移拖死。

---

## 02-model-providers.md

📊 评分：5/10

✅ 做得好的地方

- `ModelProvider`、`ModelCapabilities`、`ModelRoleMap` 这套抽象总体方向正确。
- role-based 路由是多 phase 系统的必要能力，不是锦上添花。
- 成本跟踪按 role / phase 聚合，这个视角是对的。

❌ 问题所在

- `ModelProvider` trait 只定义了 `chat()`，但 `07-multi-agent.md` 和 `15-fusion-design.md` 的 `AiPlanAgent` 直接调用 `complete_structured()` / `complete()`（`07-multi-agent.md:522-524`, `15-fusion-design.md:1404-1410`）。你们的核心 trait 连规划 agent 都支撑不了，说明抽象未闭合。
- `AgentRole::Check => ModelRole::Verify`（`02-model-providers.md:309-320`），而 `Phase::Finish` 又被映射到 `AgentRole::Check`（`07-multi-agent.md:204`, `15-fusion-design.md:179`）。但成本示例又把 finish 记成 Opus（`02-model-providers.md:776-781`）。这意味着 finish phase 根本没有独立模型槽位，文档却默认它有。
- `ChatEvent::Error(ProviderError)` 被建模成流内事件（`02-model-providers.md:160-170`），但 `chat()` 本身又返回 `Result<Stream, ProviderError>`。这是两层错误通道。更糟的是 `01-agent-loop.md` 的 multiplexer 根本没处理流内 Error。
- `AnthropicProvider::count_tokens()` 用 `cl100k_base` 近似 Anthropic tokenizer（`02-model-providers.md:439-446`）。这对预算估算可以接受，对“是否 prompt too long”前置决策不够可靠。你们后文把 token 预算当控制逻辑用，这里就不能靠“差不多”。
- `ProviderRegistry::role_routes` 允许运行时 `/model` 修改（`02-model-providers.md:611-617`），但没有说明并发 turn 如何观察到一致快照。配置和执行线程的可见性不清楚。

🔧 具体修改建议

- 扩成统一推理接口，不要再让 plan agent 偷 API：

```rust
enum InferenceRequest {
    Stream(ChatRequest),
    Structured(StructuredRequest),
}

trait ModelProvider {
    async fn infer(&self, req: InferenceRequest) -> Result<InferenceHandle, ProviderError>;
}
```

- 增加 `ModelRole::Finish`，不要复用 `Verify`。
- token 计数分两档：`estimate_tokens()` 和 `enforced_limit_tokens()`，后者必须由 provider 特定实现保证保守。

⚠️ 风险点

- provider 抽象如果不先收口，后面的 plan/check/summary 全会各自偷接口。
- finish/check 共用模型槽会导致你们无法独立调优“便宜验证”和“最终收尾”。

---

## 03-tool-system.md

📊 评分：4/10

✅ 做得好的地方

- `Tool` trait 的基本形状还算干净。
- 对进度事件、并发 hint、schema 描述的关注是有价值的。
- 把 Task 三件套作为一类工具写明，至少没有继续把多 agent 当神秘外挂。

❌ 问题所在

- 权限检查重复。Executor 里已经做 `permission.evaluate()`（`03-tool-system.md:187-191`），`Read`/`Write`/`Bash` 内部又各自直接 `ctx.permission.check_*()`（`03-tool-system.md:285`, `322`, `397`）。这会把同一请求走两套策略、两套审计、两套缓存 key。
- `Agent` / `Task` 的 `side_effects()` 都写成 `None`（`03-tool-system.md:454`, `696`），这是严重错误。它们是“副作用转发器”：子 agent 之后会读文件、写文件、跑 shell、联网。权限系统如果把它们当无副作用，等于留了提权隧道。
- `TaskManager::register()` 把 registry 里的 PID 写成 `std::process::id()`（`03-tool-system.md:615-621`）。那是当前宿主进程 PID，不是子 agent PID。你们后面 `status`、`kill`、registry 活性判断就都失真了。
- 并发模型没闭环。Executor 使用 `ByResource`，但 `Tool` trait 没有资源键接口；代码里用到 `self.queue` 和 `has_exclusive_in_flight()`，结构体里却没定义（`03-tool-system.md:198-200`）。这说明并发设计仍停留在口号层。
- `Task` 后台任务只是内存里的 `TaskHandle`。进程重启以后 `TaskOutput` / `TaskStop` 全丢。可你们又把它写成流水线底层 API，这在崩溃恢复语义上根本站不住。

🔧 具体修改建议

- 明确 delegated effect：

```rust
enum SideEffects {
    None,
    LocalWrite,
    Shell,
    Network,
    Delegated { max_scope: Scope },
}
```

- `Tool` 增加 `resource_key(&args)`，由 executor 统一做锁与排队。
- 子 agent 如果是进程内 task，就不要写 registry PID；如果要写 registry，就必须真的是子进程或独立可探活单元。

⚠️ 风险点

- 这是当前最明显的安全洞之一。攻击者不需要直接骗 AI 跑 `Bash`，只需要骗它调一个“无副作用”的 `Task` 即可。
- 工具并发一旦真上量，当前设计会在文件写入和后台任务管理上出现幽灵 bug。

---

## 04-context-management.md

📊 评分：5/10

✅ 做得好的地方

- 微压缩、collapse、session summary 的分层是合理的。
- `ContextManifest` / `ContextEntry` 作为流水线输入资产，这个抽象值得保留。
- 让 plan/research 预先选择上下文，而不是让 implement agent 盲搜，这是正确方向。

❌ 问题所在

- 你们把“流水线上下文注入”放了两次：一次是 `PreApiPipeline` 里的 `ContextManifestPass`（`01-agent-loop.md:463-467`），一次是 Hook `ContextInjector`（`04-context-management.md:475-585`）。这不是冗余，是冲突。谁负责注入、何时注入、失败时谁报错，全都不清楚。
- `ContextManifest::load()` 遇到坏行只 `warn` 然后跳过（`04-context-management.md:451-457`）。对于普通 REPL 也许可以，对流水线计划产物绝对不该这样。坏的 `implement.jsonl` 应该让 phase 失败，而不是静默降级成缺上下文。
- `12.6 fallback` 里对 check 直接退回硬编码 `.claude/commands/trellis/check.md`（`04-context-management.md:629-631`）。这让本该 native 的 Rust 注入器重新依赖 legacy 平台目录，属于抽象污染。
- `build_implement_context()` 会把目录下 Markdown、`prd.md`、`info.md` 全文拼进去（`04-context-management.md:536-571`），但没有 token 预算、去重、大小上限。你们只是把“AI 自己乱读太多文件”换成了“系统帮它一次性塞爆”。
- `build_prompt()` 用字符串 replace（`04-context-management.md:574-583`），结构太脆，不适合未来加入更多 segment 或做 escaping。

🔧 具体修改建议

- 强制统一注入入口：

```rust
enum InjectionMode {
    StrictPipeline,
    BestEffortInteractive,
}

struct InjectedContext {
    prompt_prefix: String,
    token_cost: u64,
}
```

- 只有 Hook 注入或只有 Pre-API 注入，二选一，不要双轨。
- `StrictPipeline` 下 JSONL 解析失败必须 hard error。

⚠️ 风险点

- 现在的设计极容易把“计划阶段产物损坏”伪装成“模型自己发挥不好”。
- 上下文注入如果不做预算和去重，后续你们会反过来用 compactor 压自己刚注入的内容，纯内耗。

---

## 05-permissions.md

📊 评分：4/10

✅ 做得好的地方

- 威胁模型比多数 agent 项目严肃得多。
- rules DSL、审计日志、secret scan 的方向基本正确。
- 明确讲了 pipeline phase scope，这一点优于很多只会说“后面再加权限”的方案。

❌ 问题所在

- `BypassPermissions` 模式配上 Windows `Sandbox::NoOp`（`05-permissions.md:66-70`, `401-402`），等价于“Windows 上无条件全放行”。这是红线级问题。
- 权限模型没有覆盖 delegated effect。`PermissionRequest` 只描述当前 tool（`05-permissions.md:78-83`），但 `Agent`/`Task` 会启动后续一整棵工具树。你们没有把“子 agent 能做什么”作为一次需审批的能力包来建模。
- `10.4 worktree 外的变更禁止`（`05-permissions.md:352-354`）和 `00-overview.md` 的“OS 保证 worktree 隔离”一起读，会让人误以为双保险已经有了。实际上真正存在的只有策略检查，没有文件所有权隔离。
- Hook 在 permission 之前可 `Modify`（`05-permissions.md:361-381`），但文档没有要求“修改后重新分类、重新算 cache key、重新审计原始参数与改写后参数差异”。这会让安全审计失真。
- `ShellPolicy::Classified(hashset![RiskClass::ReadOnly, RiskClass::Shell { .. }])` 这种示例（`05-permissions.md:330-333`）本身暴露出类型模型并不自洽。你们其实还没有把 shell 风险表达清楚。

🔧 具体修改建议

- 引入 delegated approval：

```rust
struct DelegatedCapability {
    child_scope: Scope,
    child_tools: BTreeSet<String>,
}

enum PermissionSubject {
    DirectTool(PermissionRequest),
    DelegatedAgent(DelegatedCapability),
}
```

- 禁止 `BypassPermissions` 在 `Sandbox::NoOp` 平台生效。
- 对 Hook 的 `Modify` 增加二次分类和“前后参数双审计”。

⚠️ 风险点

- 这套权限系统最危险的不是明显的 `rm -rf /`，而是“看起来无害的高层工具”。
- 一旦出现权限事故，你们现在的审计记录也不一定能还原真实路径。

---

## 06-mcp.md

📊 评分：3/10

✅ 做得好的地方

- 你们知道 MCP 不只是 tool，还有 resource / prompt / elicitation / sampling。
- 把 GitHub MCP、Exa MCP、per-phase MCP 规则写进设计，说明不是把协议摆设化。

❌ 问题所在

- `StdioTransport` 按行读 JSON（`06-mcp.md:102-109`），这是错误的协议假设。stdio 模式需要 framing，不是 newline JSON。这个不是“实现细节以后补”，这是能不能连通真实 server 的基本面。
- `Transport` trait 只有 `send/recv/close`（`06-mcp.md:69-75`），没有 request-id 复用器、并发响应匹配、notification 分发通道。可后文 `McpToolBridge` 却假设存在 `wait_response(ctx.invocation_id, ...)`（`06-mcp.md:247-249`）。抽象层和使用层不匹配。
- `McpServerConfig` 核心类型没有 `headers`、`scope` 字段（`06-mcp.md:49-57`），但配置示例大量使用这两个字段（`06-mcp.md:462-468`, `602-607`）。这是文档内 schema 直接不一致。
- 所有 MCP tool 都被桥接成 `ConcurrencyHint::Safe + SideEffects::Network`（`06-mcp.md:229-235`）。这太粗暴。`github__create_pr` 和 `postgres__read_query` 的风险等级根本不是一回事。
- `elicitation/create` 通过 `AskUserQuestion` 回 UI（`06-mcp.md:381-396`），但没有定义当前工具调用在等待用户输入期间的取消、超时、重入处理。容易死锁。

🔧 具体修改建议

```rust
struct McpConnection {
    pending: HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>,
    notif_tx: mpsc::Sender<JsonRpcNotification>,
}

async fn read_framed(reader: &mut impl AsyncRead) -> Result<JsonRpcMessage, TransportError>;
```

- `McpToolInfo` 必须扩充为带风险元数据，由 permission 层消费。
- `McpServerConfig` 的 Rust 类型必须和配置示例一字不差。

⚠️ 风险点

- 如果 MCP 是 1.0 重要卖点，那当前文档对应的实现会在第一批真实 server 上翻车。
- 这块一旦做错，会把工具层、权限层、UI 确认流全部带崩。

---

## 07-multi-agent.md

📊 评分：4/10

✅ 做得好的地方

- 至少承认了四种多 agent 模式不是一回事。
- worktree / registry / task / verifier 被放进同一篇文档，方便看全貌。
- Plan agent 拒绝权和 Ralph Loop 被明确定义，这比多数“自治 agent”方案真实。

❌ 问题所在

- `.sakura/tasks/` 同时被 Swarm 和 Pipeline 使用（`07-multi-agent.md:74-84` 与 `117-120`）。这会直接制造命名、生命周期和 CLI 语义冲突。一个目录不该同时是“任务板条目”和“流水线任务根”。
- phase 图不稳定。文档一处说长任务切 6 phase：Brainstorm/Research/Implement/Check/Finish/CreatePr（`07-multi-agent.md:131-137`），另一处 enum 又包含 `Plan`、`Debug`、`RecordSession`（`07-multi-agent.md:183-195`），测试还期待 `Phase::Plan` 真进入 `PipelineEngine`（`07-multi-agent.md:695-700`）。
- `Brainstorm` 映射到 `AgentRole::Human`（`07-multi-agent.md:197-208`），但 `run_to_completion()` 对所有非脚本 phase 都按 AI agent spawn（`07-multi-agent.md:314-323`）。那 `Human` 怎么 spawn？谁提供 `AgentFactory::spawn(Human, ...)`？没说。
- `PipelineState::advance()` 和 `advance_to_role()` 并存（`07-multi-agent.md:232-259`）。这本质上还是双权威问题。
- `start` 流程写成“启动 dispatch agent（或直接跑 PipelineEngine）”（`07-multi-agent.md:623`），说明你们自己还没决定 native pipeline 是否需要 dispatch。
- `AiPlanAgent::execute_plan()` 里使用 `task.dir`（`07-multi-agent.md:539`），`status` 命令又 `task_store.get(&agent.task_dir)`（`07-multi-agent.md:648`），而 `TaskStore::get` 的签名在 08 文档里是按 `task_id: &str`。接口对不上。

🔧 具体修改建议

```rust
enum MultiAgentMode {
    SessionFork,
    SessionTeammate,
    SwarmBoard,
    PipelineRun,
}

enum PhaseNodeKind {
    HumanGate,
    Agent(AgentRole),
    Script(ScriptPhase),
}
```

- Swarm 任务板与 Pipeline 任务目录彻底分家。
- 定死一个 canonical phase graph，不再让 `Plan` 同时既是 pipeline phase 又是 pipeline 外前置命令。

⚠️ 风险点

- 这是整个设计里最可能失控成“超级大文件 + 超级大状态机”的模块。
- 如果这里不收口，后面每个 crate 都会被迫知道四种模式的全部细节。

---

## 08-session-memory.md

📊 评分：4/10

✅ 做得好的地方

- 先把 Session 和 Task 分开，是对的。
- JSONL 权威、SQLite 可重建，也是合理取舍。
- `.current-task` 指针和按 task 汇总 session 成本，这些都实用。

❌ 问题所在

- `Task` struct 没有目录字段（`08-session-memory.md:303-330`），但实现和测试到处使用 `task.dir`（`08-session-memory.md:509`, `07-multi-agent.md:539`, `09-plugins-skills.md:479`, `15-fusion-design.md:1475`）。这不是笔误级别，是类型设计没有收敛。
- `sakura start` 会把任务目录复制到 worktree（`11-cli-config.md:146-149`, `00-overview.md:294-297`），但 `SakuraTaskStore` 明确根在项目 `.sakura/tasks/`（`08-session-memory.md:368-410`）。于是 `task.json` 到底以主 repo 那份为准，还是 worktree 里的副本为准？你们没有回答。
- `SessionWriter` 的 `flush_loop()` 无视 `FsyncPolicy`，硬编码 2 秒 interval；还用 `.ok()` 吞掉 `flush_batch` 错误（`08-session-memory.md:64-70`）。这和“可靠性预算”完全相反。
- `TaskStore::advance_to_role()` 是整文件读-改-写，没有锁、没有 temp-rename、没有 compare-and-swap（`08-session-memory.md:401-410`）。一旦 hook、CLI、status、cleanup 并发触碰，它就会丢更新。
- `rebuild_state()` 给 `state.tools` 赋值（`08-session-memory.md:147-149`），但 01 文档里的 `SessionState` 没这个字段。文档之间已经漂了。

🔧 具体修改建议

```rust
struct TaskRef {
    id: TaskId,
    repo_rel_dir: PathBuf,
}

async fn update_task_json(task_json: &Path, f: impl FnOnce(&mut Task)) -> Result<(), TaskError> {
    let _guard = lock_file(task_json).await?;
    write_temp_then_rename(task_json, updated_task_bytes).await
}
```

- 明确只有一份 `task.json` 可写；worktree 内若需要访问，最多做只读镜像或符号引用，不要双写。

⚠️ 风险点

- 只要一引入真实并发，这个模块就会制造状态分叉。
- 数据层一旦分叉，后面的权限、TUI、status、cleanup 都会一起出错，而且很难排查。

---

## 09-plugins-skills.md

📊 评分：5/10

✅ 做得好的地方

- 兼容 `.claude/` 资产是现实主义，不是原教旨。
- Agent Definition 作为迁移桥梁，这个选择有实际价值。
- 你们意识到 Hook 不能只停留在 shell 命令层。

❌ 问题所在

- 这篇把 plugin、skill、slash command、hook、agent definition 五种完全不同的扩展点揉在一起，边界不清。用户扩展面和 pipeline 内建机制混成一锅。
- Skill 注入示例直接改 `self.state.system_prefix`（`09-plugins-skills.md:188-194`），但 01 文档的 `SessionState` 根本没有这个字段。扩展系统和核心 state 没对齐。
- `AgentDefinition::load()` 在 `sakura-agent` 里返回 `PluginError`（`09-plugins-skills.md:396-404`）。错误类型所有权都没站稳，crate 边界肯定会继续污染。
- `resolve_command_path()` 硬编码 `.sakura/.claude/.cursor/.codex` 多套路径（`09-plugins-skills.md:498-507`）。兼容逻辑直接进运行时核心路径解析，后面会越来越难拔掉。
- HookRegistry 同时支持通用 `RustHook` 和专门的 `ContextInjector` / `SubagentStopVerifier` 列表（`09-plugins-skills.md:266-280`）。这是两套扩展模型，会分裂。

🔧 具体修改建议

```rust
mod user_ext {
    pub struct Plugin;
    pub struct Skill;
    pub struct SlashCommand;
}

mod runtime_ext {
    pub struct HookDef;
    pub struct AgentDefinition;
}
```

- `ContextInjector` / `Verifier` 要么就是特殊 Hook trait，要么就是完全独立的 pipeline service，不要双轨并存。

⚠️ 风险点

- 继续这样扩展，最终任何一个兼容需求都会把核心模块拖进平台遗留逻辑。
- 扩展点没有层级，会让安全模型和加载顺序越来越难预测。

---

## 10-tui.md

📊 评分：6/10

✅ 做得好的地方

- Transcript / diff / syntax highlight 设计基本成熟。
- Pipeline 面板和 Registry 视图确实有产品价值，不是花哨功能。
- TUI 作为 `SessionEvent` 的投影层，这个方向是对的。

❌ 问题所在

- `10.1` 定义了 `SessionEvent::PipelineUpdate`（`10-tui.md:307-332`），但 `01-agent-loop.md` 的 `SessionEvent` 只有 `PhaseStarted/PhaseProgress/PhaseCompleted/RalphIteration`（`01-agent-loop.md:248-274`）。UI 期望的事件协议和核心实际协议不一致。
- `run()` 每 16ms 全量 draw（`10-tui.md:77-108`），没有 dirty-state 判断。对长 transcript、语法高亮、大 diff 来说，这是无谓烧 CPU。
- Registry 视图通过轮询 `registry.list()` 每 5 秒更新（`10-tui.md:441-447`），而 transcript/pipeline 是事件驱动。两个时间基不一致，会造成“UI 看到的 agent 已死，但 transcript 还在刷”这类状态撕裂。
- Pipeline 面板要求 phase 成本、耗时、detail、iteration 全量可见（`10-tui.md:291-303`），但 pipeline engine 文档并没有提供一个稳定的 UI 投影接口。

🔧 具体修改建议

```rust
enum UiEvent {
    Session(SessionEvent),
    PipelineSnapshot(PipelineUiSnapshot),
    RegistrySnapshot(RegistrySnapshot),
}

if self.state.is_dirty() || spinner_needs_tick {
    self.draw()?;
}
```

- 不要让 TUI 自己拼 phase 状态；由 pipeline 层产出已经归一化的 `PipelineUiSnapshot`。

⚠️ 风险点

- UI 协议不先定死，后面你们会一边改引擎一边改 TUI 映射，反复破坏回归测试。
- 这篇文档看起来很完整，但它依赖的上游事件源目前并不存在统一版本。

---

## 11-cli-config.md

📊 评分：4/10

✅ 做得好的地方

- CLI 面向用户的命令面基本完整。
- `plan/start/status/cleanup/create-pr/task` 这组命令能让长任务工作流被显式化。
- worktree.yaml 的最小 schema 容易理解。

❌ 问题所在

- `sakura start` 的职责不稳定。文档一会儿说“启动 dispatch agent”（`11-cli-config.md:130`, `169`），一会儿别处又说可以直接跑 `PipelineEngine`。入口语义没定死。
- CLI 示例和 clap 结构不一致。Print 模式示例用了 `--output-format`（`11-cli-config.md:61-64`），但 clap 没这个字段；更糟的是 `--verbose` alias 被写到了 `no_color` 上（`11-cli-config.md:494-496`），这已经不是设计问题，是明显文档错误。
- `create-pr` 既被当作 pipeline 内 `CreatePr` phase，又是可独立手动运行的子命令（`11-cli-config.md:241-259`）。那它是幂等补偿动作、强制末阶段动作，还是用户随时可触发的脚本？没定义。
- 全文大量使用 `~/.sakura/...` 路径（如 `09.1`），但没有任何一处定义配置加载器是否、何时、以什么规则做 `~` 展开。
- `worktree.yaml` schema 太薄。后文其实需要 copy 目录、submodule 策略、phase-specific verify、环境模板、失败处理，但这里没承载。

🔧 具体修改建议

```rust
enum StartMode {
    NativePipeline,
    DispatchCompat,
}

#[derive(Args)]
struct PrintArgs {
    #[arg(long)]
    output_format: Option<OutputFormat>,
}
```

- `create-pr` 需要明确前置条件，例如“仅允许当前 phase 为 Finish 或 CreatePrPending 时执行”。
- 在 config crate 中定义统一的 path canonicalization 规则。

⚠️ 风险点

- CLI 是用户感知层。这里如果继续摇摆，产品会表现为“文档说能这么跑，程序却是另一套语义”。
- 手动命令和自动 phase 不分工，会把流水线状态机打穿。

---

## 12-project-structure.md

📊 评分：4/10

✅ 做得好的地方

- 仓库结构盘点完整。
- 把测试、wasm SDK、xtask、CI 都考虑到了，不是只写核心代码目录。
- 用 workspace 统一依赖版本，这点是 Rust 惯用法。

❌ 问题所在

- 依赖方向自相矛盾。`12-project-structure.md §3` 画出 `cli -> pipeline -> agent`（`12-project-structure.md:225-238`），但 `15-fusion-design.md §13.3` 又画成 `agent -> pipeline`（`15-fusion-design.md:1675-1680`）。这不是画图误差，而是 crate 边界还没定。
- crate 数量对当前阶段过多。你们不是在维护一个成熟 workspace，而是在规划 0.x。`sakura-hook`、`sakura-skill`、`sakura-plugin`、`sakura-task`、`sakura-registry`、`sakura-pipeline`、`sakura-worktree`、`sakura-session`、`sakura-context` 同时拆开，会让两人团队死于胶水代码。
- 体积预算不可信。workspace 依赖里 `wasmtime`、`syntect`、`sqlx`、`git2`、`opentelemetry`、`tokio full` 全上（`12-project-structure.md:126-198`），和 00 文档的 `≤15MB musl` 目标冲突。
- `plugin-wasm` 风险在 13 文档里被提到（`13-implementation-plan.md:325`），但这里的 Cargo 模板没有真正体现 feature 设计。只看到 `pipeline` feature，没有 `plugin-wasm`。
- `pipeline` 只在 `sakura-cli` 层 optional（`12-project-structure.md:558-565`）没有意义。如果 `sakura-agent`、`sakura-task`、`sakura-proto` 早已把 pipeline 类型渗透进去，CLI 关 feature 也无法真正裁剪。

🔧 具体修改建议

```text
第一阶段先收敛到 6 个 crate：
1. sakura-core
2. sakura-provider
3. sakura-tools
4. sakura-permission
5. sakura-session
6. sakura-pipeline (optional)
```

- 等语义稳定后，再按“编译时间/边界测试收益”拆二级 crate。
- 先写 feature 矩阵，再反推 Cargo 模板，不要先把依赖堆满。

⚠️ 风险点

- 当前结构不是“模块化”，而是“预先过度分层”。
- 一旦依赖方向晚期才修，会触发 workspace 级大返工。

---

## 13-implementation-plan.md

📊 评分：3/10

✅ 做得好的地方

- 你们知道风险最大的是 pipeline/worktree/registry/task，所以试图前置。
- 每个 phase 有大致交付物和 milestone，便于项目管理。

❌ 问题所在

- `Phase 0` 和 `Phase 1` 明显重叠。Phase 0 已经在做 workspace、proto、util、cli skeleton（`13-implementation-plan.md:364-386`），Phase 1 又再做一遍基础骨架（`13-implementation-plan.md:76-84`）。这说明依赖顺序其实没理顺。
- 00 文档把 `Notebook`、`LSP`、`remote session`、`voice mode` 定义为 `1.x`（`00-overview.md:94-100`），结果 `Phase 11: Beta Hardening` 又把 LSP、远程 session、Notebook 放回 1.0 之前（`13-implementation-plan.md:250-255`）。路线图和产品目标不一致。
- 33 周 / 2 人的估算过于乐观（`13-implementation-plan.md:284-302`）。你们要做的是：跨平台沙盒、多 provider、MCP、多 agent、worktree、WASM 插件、TUI、session/task 存储、PR 自动化。这个范围不是“紧一点”能挤出来的。
- 风险表漏掉最大雷：phase 状态双权威、MCP framing 错误、Agent/Task 权限洞、task.json 双写源。
- Done 标准偏 demo。比如 “能从 plan 一路跑到 create-pr” 不是架构完成，可能只是 happy path 演示。

🔧 具体修改建议

```text
把里程碑改成“关闭架构风险”而不是“加功能”：
M1 关闭 crate 依赖环
M2 关闭 phase 状态双写
M3 关闭 delegated permission hole
M4 再做真实 MCP/插件/TUI
```

- 1.0 范围先缩到：单平台 native pipeline、单一 task source-of-truth、最小 provider/tool 集。

⚠️ 风险点

- 按当前计划推进，团队最可能在 Phase 5-9 之间爆炸式返工。
- 计划文档本身在鼓励“先做一堆功能，最后再发现核心边界错了”。

---

## 14-trellis-analysis.md

📊 评分：7/10

✅ 做得好的地方

- 这是整套文档里信息密度最高、最有真实工程感的一篇。
- 对 Hook 驱动上下文注入、Ralph Loop、worktree、registry、task.json/jsonl 的拆解基本到位。
- 抓到了 Trellis 真正的价值，不是停留在“多 agent 很酷”。

❌ 问题所在

- 这篇过于欣赏 Trellis，批判力度不够。尤其是对“为什么这些机制在 Trellis 外挂层可行，但内化到 Sakura 核心后会变成架构债”分析不足。
- 把 `update_current_phase` 评价为“神来之笔”（`14-trellis-analysis.md:1235-1268`）有点轻率。它在 Trellis 成立，是因为 Trellis 接受 phase 是“系统观察到的工具调用进展”；Sakura 想做强类型内核时，这种语义可能过粗。
- 已经看到 worktree 会复制 `node_modules` 带来极大磁盘代价（`14-trellis-analysis.md:894-899`），但没有继续追问：Sakura 是否也能承受这套代价，尤其是在本地开发机上同时跑多个 agent 时。
- CLIAdapter 的章节很强，但结论没有充分强调：Trellis 通过外部适配器保住了内核运行时的纯度。Sakura 去掉适配器后，也就去掉了一层重要边界。

🔧 具体修改建议

```text
新增一节《哪些 Trellis 机制不应直接内化》：
1. 外部协调层的价值
2. Hook 旁路与核心状态机的边界
3. worktree 成本对本地工具的影响
```

- 评价矩阵里增加一列“内化后会新增的复杂度”。

⚠️ 风险点

- 这篇如果继续作为 15 的前提，而不补批判段落，融合设计会天然偏向“多搬一点总没错”，这是错的。

---

## 15-fusion-design.md

📊 评分：3/10

✅ 做得好的地方

- 知道要借什么，不借什么，这一点比很多“全盘照搬”方案强。
- `Phase`、`PipelineState`、`ContextManifest`、`PlanAgent` 这些类型草图有讨论价值。
- 你们确实在努力把 Trellis 的经验翻译成 Rust 术语，而不是只做概念搬运。

❌ 问题所在

- 这是当前全套文档里最危险的一篇。它把 Trellis 的外部编排层、Claude Code 的内核 loop、Rust 的静态类型优势三件事强行缝在一起，但没有先定义单一权威源。
- `default_linear()` 只有 `Brainstorm/Research/Implement/Check/Finish/CreatePr`（`15-fusion-design.md:231-239`），却同时保留 `Plan` 和 `RecordSession` 在 enum 内，并在别处让 plan agent 成为正式 phase（`15-fusion-design.md:148-182`, `1351-1480`）。phase 图根本没锁死。
- 你们既说 `sakura-pipeline` 编排 `sakura-agent`，又在多处把 pipeline 类型直接回灌进 agent（参见 01/12/15 多篇）。这不是融合，是互相污染。
- 代码草图大量依赖不存在的 API 或字段：`provider.complete()`（`15-fusion-design.md:1407`）、`TaskStore.save()`（`15-fusion-design.md:1464`）、`task.dir`（多篇复用）、`task.worktree_path.unwrap()` 用在 plan 后立即输出任务目录（`15-fusion-design.md:1475`，而 worktree 还没创建）。
- Registry 示例不是原子实现。`with_lock()` 写入时读取/写回都不是 rename-based，`load()` 又完全不加锁（`15-fusion-design.md:1128-1166`）。对多进程 registry 来说，这不够。
- 对性能和体积收益的断言过头。`0ms hook`、`15MB 全功能二进制`、`快 10 倍` 这些说法没有看到足够严谨的前提。

🔧 具体修改建议

```rust
enum PhaseStateOwner {
    PipelineEngineOnly,
}

enum HookEffect {
    RewritePrompt(String),
    EmitObservation(PhaseObservation),
}

// Hook 不得直接提交 phase 状态
struct PhaseObservation {
    subagent_role: AgentRole,
    is_finish: bool,
}
```

- 先把 `Phase` 图冻结，再讨论任何 Rust API。
- 把“native pipeline”与“dispatch 兼容层”彻底分开；兼容层存在就承认它是 compat，不要混进内核。
- 所有示例代码必须过一轮“接口对齐审查”，删掉不存在的方法和字段。

⚠️ 风险点

- 如果你们按这篇直接编码，最终代码会同时拥有 Trellis 式外部协调思维和内核式状态机思维，两个都做不干净。
- 这是整套项目最需要重写的一篇，不是最该“边写边修”的一篇。

---

## 总体评估

架构整体评分：4/10

最大的 3 个风险

- `Phase` / `Task` 状态没有单一权威源。`PipelineEngine`、Hook `advance_to_role()`、CLI `create-pr` 都在动同一份状态，必然产生 split-brain。
- 安全模型没有闭环。`Agent` / `Task` 这种 delegated effect 工具被当成低风险处理，`BypassPermissions` 又和弱沙盒平台混用，设计上留了提权通道。
- crate 边界和运行时边界同时不稳定。`sakura-agent` 和 `sakura-pipeline` 的依赖方向反复横跳，导致你们还没开始实现就已经在透支可维护性。

最值得保留的 3 个设计决策

- 把 `Task` / `ContextManifest` / `Worktree` / `Registry` 作为长任务外部状态，而不是只靠 session transcript 硬撑。
- role-based 模型路由这个思路本身是对的，只是当前 role 设计还没收敛。
- 明确把 verify 从 AI 自我汇报中剥离出去，使用外部验证器，这个方向必须保留。

需要重新设计的模块列表

- `sakura-pipeline` 与 `sakura-agent` 的边界
- `task.json` / `.current-task` / worktree 复制后的单一权威源
- `Agent` / `Task` 工具与 permission/sandbox 的集成方式
- MCP 传输层与请求分发模型
- CLI 入口语义：`plan` / `start` / dispatch compat / `create-pr`
- 事件协议：engine event、pipeline event、UI event 的统一层

与 Claude Code 相比的优势

- 类型系统天然更适合表达 phase、role、state machine、permission envelope 这些长期会变复杂的概念。
- 如果边界收得住，Sakura 的 task/worktree/registry 模型会比 Claude Code 的单 session 方案更适合长任务。
- 原生统一二进制和本地存储布局，理论上能带来更好的部署和可测试性。

与 Claude Code 相比的劣势

- 你们现在的复杂度已经明显超过 Claude Code，但还没有它的成熟实现与经验沉淀。
- Claude Code 的核心循环虽然大，但“谁负责什么”相对单一；Sakura 当前文档把责任切得过多又不干净。
- 你们把 Trellis 的外挂式灵活性内化到了核心，收益还没拿到，复杂度先全部吃下去了。
- 在权限、MCP、状态持久化这三块，当前蓝图的可实现性还不如 Claude Code 的保守方案可靠。

---

## 具体技术质疑

Rust crate 依赖选择是否合理？

- 不合理。crate 数量过多，边界尚未稳定就先拆仓。当前更像“按概念拆 crate”，不是“按稳定边界拆 crate”。
- `wasmtime`、`sqlx`、`syntect`、`git2`、`opentelemetry` 全部进入 workspace 主依赖，同时又承诺极小静态二进制，这个取舍没有被诚实书写。
- `sakura-agent` / `sakura-pipeline` / `sakura-task` / `sakura-hook` 之间明显还缺一个更小的共享领域层，否则依赖会继续互相渗透。

异步模型（tokio + futures）是否存在隐患？

- 有，而且不少。
- 取消语义现在停留在口号层。真正麻烦的是 `spawn_blocking(git2)`、子进程 hook、后台 task、MCP transport、registry 轮询，它们都没有统一取消协议。
- 多处设计默认 `mpsc` + `JoinSet` 就能解决一致性问题，但没有定义“谁拥有 join handle，谁负责 drain，谁负责 abort”。
- provider 流、tool 执行、pipeline phase、UI 渲染都在发事件，但没有一个明确的 backpressure 策略矩阵。

类型设计是否过于复杂或过于简单？

- 两头都占了。
- 复杂的地方：`Phase`、`AgentRole`、`ModelRole`、`TaskStatus`、`PhaseStatus`、`VerifierVerdict`、`PhaseOutcome` 等状态集合太多，却没有统一的层级关系。
- 简单的地方：`Task` 缺少目录身份和不变量，`PermissionRequest` 缺 delegated scope，`Transport` 缺请求关联，`Tool` 缺资源锁键。
- 目前的类型设计给人的感觉是“枚举很多，但不变量没有真正被类型承载”。

错误处理策略是否一致？

- 不一致。
- 有的模块用 `Result`，有的模块用 `ToolResult::Error`，有的模块用 `HookDecision::Block`，有的模块直接 `warn` 然后跳过。
- `SessionWriter` 吞 flush 错误，`ContextManifest` 吞坏行，Registry 读取不加锁，MCP transport 忽略 framing 错误来源，这些都破坏了“错误诚实可见”的总原则。
- 你们需要一张明确的错误分层表：可恢复、可降级、必须失败、必须审计。

测试策略是否充分？

- 不充分。
- 现在大多数测试都是 happy path，缺少真正该做的 invariant test。
- 缺的关键测试包括：
- phase 状态机不可逆转测试
- Hook 改写后权限重新分类测试
- `task.json` 并发更新竞争测试
- registry 跨进程读写一致性测试
- MCP framing / notification / concurrent request 测试
- Agent/Task delegated permission 边界测试
- worktree 复制与单一权威源测试

---

## 最后结论

这套文档有不少高价值想法，但还不是一套可以安全开工的蓝图。

当前最该做的不是继续补功能文档，而是先把下面四件事定死：

1. `task.json` 和 phase 状态到底谁写、谁读、谁是唯一权威。
2. `sakura-agent` 是否知道 pipeline；如果知道，知道到什么程度。
3. `Agent` / `Task` 这类 delegated tool 如何进入 permission 模型。
4. MCP、registry、task store 这些跨进程组件的并发与持久化协议到底是什么。

在这四件事没收口之前，继续往下写 crate、CLI、TUI、插件、PR 自动化，只会把返工成本越堆越高。
