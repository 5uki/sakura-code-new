# 00. Sakura Code · 项目总览

**版本:** 0.1.0(设计阶段,已吸收审查意见修订)
**目标语言:** Rust(edition 2024,MSRV 1.82)
**定位:** 一个 Rust 原生、provider 无关、多 Agent 优先的终端编码工具。既拥有 Claude Code 级别的单 Agent 功能完备性,又在架构层面内建 Trellis 式的多 Agent 流水线编排能力。

---

## 1. 意图宣言

Sakura Code 是一款运行在终端里的 AI 编码 agent。它从一个或多个大语言模型流式接收 token,以 tool 的形式对本地文件系统、网络和 shell 执行操作,并与其他 agent 协作——包括 fork 出来的一次性子 agent、常驻的进程内队友、跨 session 的 swarm 任务板,还有一条**完整的多 Agent 流水线**(research → plan → implement → check → finish → create-pr)。

Sakura Code **不是** Claude Code 的 Rust 移植,**也不是** Trellis 的 Rust 移植。它采纳两者经生产环境验证的模式——

- 来自 **Claude Code**:流式 agent loop、分层上下文压缩、严格的权限管道、Model Context Protocol、插件/Skill 系统。
- 来自 **Trellis**:阶段流水线(Phase Pipeline)、Hook 驱动的上下文注入、Ralph Loop 自验证、Worktree 隔离、Agent Registry、task.json + JSONL 上下文清单。

然后用 Rust 异步运行时把这些模式重新实现,并通过类型系统和**编译期穷举**把运行时不变量变成编译期约束。最终获得三条结构性优势:

1. **单一静态二进制**(核心版 ≤ 15 MB,默认版 ≤ 30 MB,全功能版 ≤ 50 MB,`musl` 目标)——冷启动 200ms 以内,热启动 50ms 以内。没有 Node.js、没有 Bun、没有 Electron、没有 Python 解释器。
2. **provider 无关的核心**——模型、工具、权限、存储都藏在 trait 背后。默认构建自带 Anthropic、OpenAI、Google(Gemini)、Ollama、OpenRouter 和任何 OpenAI 兼容端点的适配器。选 provider 是一行配置;让同一 session 里不同的 **agent 角色**选不同 provider 是内建模式,不是外挂。
3. **多 Agent 原生**——Claude Code 把 subagent 作为后来添加的功能(`AgentTool` 成了最大的单个文件,228 KB);Trellis 把多 Agent 流水线作为外部工具强加给 Claude Code。而 Sakura Code 把 fork subagent、常驻队友、跨 session swarm 板、**以及 Trellis 式的阶段流水线** 作为**第一类类型**直接缝进 agent loop。

Sakura Code 面向的用户群体和 Claude Code 一样——想要一个能在本地读文件、改文件、跑代码、尊重权限、诚实汇报结果的 AI 编码助手的专业开发者。**表层**(slash command、skill、tool、MCP server、CLAUDE.md 式的记忆)是有意保持熟悉的。**内部**不同。

### 1.1 本次修订对原设计的 6 个关键变化

本次修订基于 GPT-5.4 审查意见(见 `16-review.md`)和原架构师的独立评估(见 `17-review-response.md`)。与之前版本相比,有 6 个关键变化:

1. **运行时不变量显式化**(本文 §14):Phase 状态的所有权、Task 的权威源、Agent 的嵌入模式、Hook 的效果类型,这四个核心不变量以 enum 形式写进 `sakura-proto`,编译期穷举。
2. **Crate 依赖方向定死**:`sakura-pipeline → sakura-agent`,单向。`sakura-agent` 不依赖 `sakura-pipeline` crate;它只接受从 `sakura-proto` 来的 `Option<Arc<PipelineContext>>` 作为可选字段。
3. **体积预算分档**:原 "≤15 MB 全功能" 改为 `core ≤ 15 MB` / `default ≤ 30 MB` / `full ≤ 50 MB` 三档,按 feature flag 实际裁剪。
4. **隔离表述纠正**:"OS 保证 agent 间隔离" 改为 "策略 + 路径 + 沙盒三层约束"。
5. **Delegated 副作用**:`Agent` 和 `Task` 工具的 `side_effects` 从 `None` 改为 `SideEffects::Delegated(DelegatedScope)`,权限链闭合。
6. **Phase 图 canonical 化**:6 个 phase(Research、Plan、Implement、Check、Finish、CreatePr),删除 Brainstorm / Debug / RecordSession,它们要么合并入别的 phase,要么移到 hook 层处理。

## 2. 设计哲学

### 2.1 用 Rust 是为了杠杆,不是为了意识形态

Sakura 选 Rust 是因为产品最硬的三个约束——启动速度、二进制大小、零 GC 的长并发 I/O——正好对准 Rust 的强项。不是因为 Rust 时髦。在 Rust 真正别扭的地方(动态插件加载、热重载、UI 状态),采取具体的折中:

- **插件加载**:拒绝原生 `.so`/`.dylib` 插件,二进制兼容性面太大、UB 风险太高。插件是 WASM 组件(`wasmtime` + component-model 绑定)或外部进程(MCP stdio、MCP HTTP)。两种模式都已经能和 provider/tool 抽象组合起来。
- **热重载**:skill、rule、slash command、CLAUDE.md 文件是数据不是代码。热重载的是**索引**不是**二进制**。
- **TUI**:`ratatui` 成熟到足够用;不够的地方向上游贡献,而不是自己造渲染器。

### 2.2 流式优先,处处可中止

每个长运行操作都是 `async_stream::Stream<Item = Event>` 或 `impl futures::Stream`。每个 stream 都可以被共享的 `CancellationToken` 取消(父子关系通过 `child_token()` 建立)。没有"每轮循环检查一次取消标志"的陷阱——取消靠**丢掉 stream** 完成,它会确定地把整个子树展开,因为每个长 await 都配对了一个 `tokio::select!` 对抗 token。

这带来两个后果:

1. **Ctrl-C 是一等操作**。中止 stream 中途、tool 中途、subagent spawn 中途,都会正确终止对应数量的工作。从来不孤儿化 tokio 任务。
2. **TUI 永远不阻塞 agent,agent 永远不阻塞 TUI**。它们通过一对 `mpsc::channel` 通信。即使 agent 在等模型,TUI 也能以 60 Hz 重绘。

**取消语义的可实现性**:审查报告担心"取消停在口号层"。实际设计里,取消是具体可验证的:

- 每个 `async fn` 内部的长 await 都包在 `tokio::select!` 里对抗 `cancel.cancelled()`。
- 外部进程(Bash、MCP stdio、git2 spawn_blocking)由 engine 持有 `Child` handle。cancel 时先 SIGTERM,5 秒不退 SIGKILL。
- Tool 的 `run()` 返回 `Result<ToolResult, ToolError>`,可显式返回 `ToolError::Cancelled`。
- 回归测试用 `proptest` 在随机时间点触发 cancel,断言没有 pending JoinHandle 遗留超过 500ms。

### 2.3 类型胜过字符串

Claude Code 把消息表达成带字符串判别符的 TypeScript 联合类型;Sakura 用带强类型 variant 的 Rust enum。这消除了 Claude Code 多年追踪的一整类 bug:tool-result 不匹配、孤儿 `tool_use` 块、microcompact 破坏。如果某个 `match SystemMessage` 忘了处理 `compact_boundary`,编译器拒绝构建。

代价是样板代码:有大约 40 个 enum,每个最多 15 个 variant。好处是编译器执行状态机。我们接受这个交易。

这条原则也适用于 Trellis 式的多 Agent 流水线——Phase 是 enum,AgentRole 是 enum,PipelineState 是编译期就有确定结构的 struct。Trellis 用 Python dict 动态访问的每处(`task_data.get("current_phase", 0)`),在 Sakura 都变成 `task.state.current`,字段错了编译不通过。

### 2.4 可观测性不可妥协

每个请求、每次 tool 调用、每次模型 fallback、每次 cache 命中/未命中、每次权限决策都输出一个结构化的 `tracing::Span` 或 `Event`。默认订阅器把人类可读日志写到 `~/.sakura/logs/sessions/<session-id>.log`(`INFO`),把 JSON 流写到 `DEBUG`(当 `SAKURA_LOG=debug`),如果没指定 `--trace` 就不往 stdout 输出任何东西。指标(OpenTelemetry)默认关闭,通过 `SAKURA_OTLP_ENDPOINT` 打开。

多 Agent 流水线的可观测性同样重要:**每个 phase 开始/结束、每次 Ralph Loop 迭代、每个 agent 的 spawn/exit、每次 context 注入** 都有 span。这让 `sakura status` 可以回答"流水线现在卡在哪?为什么?"

**span 覆盖表**(本次新增,对审查遗漏问题的回应):

| 子系统 | span 名 | 关键字段 |
|--------|---------|----------|
| agent loop | `turn.run` | `turn_id`, `model_id`, `role`, `input_tokens`, `output_tokens`, `duration_ms` |
| tool executor | `tool.execute` | `tool_name`, `invocation_id`, `resource_key`, `duration_ms`, `outcome` |
| provider | `provider.chat` | `provider_id`, `model`, `request_id`, `cache_hit`, `cache_write`, `usage` |
| pipeline | `pipeline.advance` | `task_id`, `from_phase`, `to_phase`, `caller` |
| pipeline | `pipeline.phase.run` | `phase`, `role`, `iteration`, `cost_usd` |
| worktree | `worktree.create` | `branch`, `base_branch`, `worktree_path` |
| worktree | `worktree.remove` | `worktree_path`, `keep_branch` |
| registry | `registry.add` | `agent_id`, `pid`, `task_dir` |
| registry | `registry.remove` | `agent_id`, `reason` |
| hook | `hook.on_pre_tool_use` | `hook_name`, `tool_name`, `decision` |
| hook | `hook.ralph_verify` | `task_dir`, `iteration`, `verdict` |

每个 span 默认 `INFO` 级,`DEBUG` 级加上完整参数。

### 2.5 权限是默认值

每次 tool 调用都走权限管道。管道默认"问用户一次,session 内缓存决策,决策按项目目录 scope"。没有全局 opt-out flag;`--dangerously-skip-permissions`(别名 `BypassPermissions`)存在但在**无沙盒平台(Sandbox::NoOp)上拒绝启用**——编译期和运行时双重检查。这比 Claude Code 的等效 flag 更严格,我们判断后者对生产使用太松。

**`BypassPermissions` 的硬约束**(本次修订新增):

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

Windows 上没有 landlock/seccomp 等同物,所以 `Sandbox::NoOp`。用户在 Windows 要跑 bypass,必须:

- 显式外部沙盒(Docker、Sandboxie),且
- 设置 `SAKURA_EXTERNAL_SANDBOX=1` 告诉 Sakura 外部有沙盒保护
- 否则启动失败

### 2.6 诚实胜于聪明

当 agent 失败——tool 被拒、API 错误、context 耗尽——用户看到真实原因,而不是拟人化的道歉。当 agent 成功,它精确汇报改了什么(文件 diff、跑了哪些命令、调用了哪些 API)。当 agent 不确定,它说不确定并通过 `AskUserQuestion` 工具提问。没有"乐观"的状态行暗示工作发生了而实际没发生。

这条原则在多 Agent 流水线下尤为重要。Trellis 引入 **Ralph Loop** 就是因为 check agent 经常谎报"lint 通过了"。Sakura 的 Ralph Loop 会**真的跑 lint**——`tokio::process::Command::new("sh").arg("-c").arg("pnpm lint")`——并根据 exit code 判断。AI 无法撒谎。

**诚实原则下的状态暴露**(本次新增):`Task` struct 增加 `current_observability: Option<ObservabilitySnapshot>` 字段,让 `sakura status` 能显示当前:

- 在哪个 phase
- 正在调用什么 tool(及参数 hash)
- Ralph loop 第几次迭代
- 本 phase 消耗了多少 token 和钱
- 最后一次事件的时间戳

而不是只显示笼统的 "running"。PhaseRunner 每次 tool 调用或 ralph iteration 都原子写这个字段。

## 3. 产品目标

### 3.1 主要目标(1.0 必须有)

1. **交互式 REPL + `-p`(print 模式)+ SDK 模式**。三种入口,一个 session 引擎。
2. **多 provider 模型路由**。用户按逻辑角色(`plan`、`implement`、`verify`、`finish`)+ provider 绑定(`anthropic/claude-opus-4-7`、`openai/gpt-5.4`、`gemini/gemini-2.5-pro`、`ollama/llama3.1:70b` 等)声明模型。agent loop 根据角色、成本上限、能力匹配逐轮选择。**同一流水线的不同 phase 可以用不同模型**——plan 用 Opus(深度思考),implement 用 Sonnet(速度),check 用 Haiku(便宜且够用),finish 用 Opus(最终把关)。
3. **Claude Code tool 对等**。Read、Edit、Write、Bash、Glob、Grep、WebFetch、WebSearch、TodoWrite、AskUserQuestion、Skill、NotebookEdit,加上完整的 task-management 系列(TaskCreate/Get/List/Stop/Output)和 multi-agent 系列(Agent、SendMessage、TeamCreate/Delete)。
4. **MCP 客户端**。stdio(LSP-style framing)、SSE、HTTP(streamable JSON)和 WebSocket 传输;tool、resource、prompt、elicitation、OAuth。
5. **Skill + rule + slash command**。从 `~/.sakura/skills/`、`.sakura/skills/`、`.claude/skills/`(跨兼容)加载,markdown + YAML frontmatter,按需注入。
6. **插件加载器**。Git + 本地 + marketplace 来源;manifest 声明 MCP tool、slash command、agent persona、hook、output style。用 WASM 组件做沙盒内的进程内插件。
7. **Session 持久化**。JSONL transcript + SQLite(FTS5)索引、恢复、`/export`、`/resume`。
8. **两层压缩**。微压缩(per tool result,不调 API)+ session summary(调 API,预先抽取记忆)。
9. **权限管道**带三种模式(`default`、`plan`、`bypassPermissions` 但有沙盒约束)、rule 语法、项目级缓存、可插拔解析器、**delegated 能力包**(对 Agent/Task 工具)。
10. **多 Agent**。fork subagent(一次性带 summary)、teammate(常驻 JSONL mailbox)、swarm 板(`.sakura/swarm/` 带原子 claim)。**以及 Trellis 式的 Phase Pipeline**——一个多阶段、多 agent、带 Hook 驱动注入和 Ralph 自验证的流水线。
11. **Hook**。`PreToolUse`、`PostToolUse`、`PreCompact`、`SessionStart`、`SessionEnd`、`Stop`、`SubagentStop`、`UserPromptSubmit`。和 Claude Code 相同的命令字符串模型。**此外支持 Rust 原生的 `ContextInjector` 和 `SubagentStopVerifier` 作为 `RustHook` trait 的特化**(不是独立 trait)。
12. **TUI**。`ratatui` 驱动、`syntect` 语法高亮、内联 diff 渲染、多面板(transcript + 输入 + 可选状态 + 可选任务板)。**可选 pipeline 面板**,显示当前流水线进度、Ralph 迭代次数、活跃 agent 列表。
13. **跨平台**。macOS(x86_64 + aarch64)、Linux(x86_64 glibc + musl)、Windows(x86_64)。ARM Linux 锦上添花。
14. **多 Agent 流水线 CLI 子命令**:
    - `sakura plan --name X --type Y --requirement Z`:启动 plan agent,创建任务目录。
    - `sakura start <task-dir>`:创建 worktree、直接跑 PipelineEngine(默认)或 dispatch agent(`--dispatch-compat`)。
    - `sakura status`:列出所有活跃 agent。
    - `sakura cleanup <branch>`:清理 worktree、归档任务。
    - `sakura create-pr`:commit + push + 创建 PR(仅在 phase ≥ Finish 时允许)。
    - `sakura task <subcmd>`:任务 CRUD。

### 3.2 次要目标(1.x)

1. **远程 session**(1.1)。基于 WebSocket 的 "agent 跑在另一台机器",类似 Claude 的远程模式。
2. **LSP 集成**(1.1)。按需启动 `rust-analyzer` / `gopls` / `pyright`,为 agent 查询 hover/reference。
3. **Notebook 表面**(1.2)。`.ipynb` 编辑 + 通过 Jupyter kernel 执行(复用 `NotebookEdit`)。
4. **语音模式**(1.2)。基于 Whisper 的转录 + TTS 流式。
5. **桌面应用壳**(1.3)。Tauri 壳包住同一个二进制,加平台原生通知。
6. **Submodule 支持**(1.1,来自 Trellis)。monorepo 的子模块独立 commit/push/PR。
7. **Linear 集成**(1.1,参考 Trellis `hooks/linear_sync.py`)。自动同步 task 状态到 Linear issue。
8. **DAG 流水线**(1.2)。当前 Phase 图是线性的;1.2 引入 DAG,支持 `implement-auth` 和 `implement-ui` 并行。
9. **类型状态 Pipeline**(1.2)。`Pipeline<Research>` / `Pipeline<Plan>` / ...,从编译期禁止非法状态转换。

### 3.3 明确不做

1. **不内嵌 Node.js 或 Python 运行时**。需要它们的插件自己带。
2. **不实现自己的模型推理**。没有 llama.cpp 进程内、没有 ONNX。用 Ollama 或 llama.cpp 作为外部 HTTP 服务器。
3. **不实现自己的沙盒**。用 OS 原语:Linux 上 `seccomp` + `landlock`、macOS 上 `sandbox-exec`、Windows 上 `AppContainer`。用不了的时候回落到严格权限检查并拒绝破坏性操作。
4. **不做 Web UI**。产品是终端工具。单独项目可以包一层,但核心保持 TTY-only。
5. **不维护自定义 GraphQL 或 REST API**。SDK 入口是 stdin/stdout 上的 NDJSON,和 Claude Code 暴露的程序化接口一样。
6. **不用 DSL 重写 skill/rule/hook**。它们保持 Markdown + YAML + shell 命令,让既有的 Claude Code 资产可以移植。**也支持 Trellis 式的 `.jsonl` 上下文清单**——这是对 context 注入的轻量声明式定义。
7. **不照搬 Trellis 的 CLIAdapter**。Sakura 只有一个 CLI(自己),不需要适配 14 个外部平台。但**保留 Claude Code 兼容性**——`.claude/` 目录里的 skill/hook/agent 可以通过 `sakura claude-compat` **迁移**到 `.sakura/`,运行时不直接读 `.claude/` 的 hook 配置(原因见 §4.8)。
8. **后台 `Task` tool 不跨进程持久化**。`run_in_background: true` 的 task 生命周期等于 sakura 进程生命周期。要跨进程,用 `sakura start` 启动流水线 agent(子进程)。这两个机制不同,文档明示。

## 4. 架构概览

### 4.1 Crate 拓扑(定死版)

Sakura Code 是一个 Cargo workspace。依赖方向**单向**,无循环。

```
sakura-code/
├── Cargo.toml
├── crates/
│   ├── sakura-cli/               # 二进制 target
│   ├── sakura-tui/               # ratatui 前端
│   ├── sakura-sdk/               # NDJSON SDK
│   ├── sakura-pipeline/          # ★ 流水线引擎(依赖 agent)
│   ├── sakura-agent/             # QueryEngine、turn loop
│   ├── sakura-provider/          # ModelProvider trait
│   ├── sakura-provider-anthropic/
│   ├── sakura-provider-openai/
│   ├── sakura-provider-gemini/
│   ├── sakura-provider-ollama/
│   ├── sakura-provider-openrouter/
│   ├── sakura-tool/              # Tool trait + Registry
│   ├── sakura-tools-fs/          # Read、Write、Edit、Glob、Grep
│   ├── sakura-tools-shell/       # Bash、PowerShell、REPL
│   ├── sakura-tools-web/         # WebFetch、WebSearch
│   ├── sakura-tools-agent/       # Agent、Task*、SendMessage、TeamCreate/Delete
│   ├── sakura-tools-util/        # TodoWrite、AskUserQuestion、Skill、Sleep
│   ├── sakura-permission/        # 权限管道
│   ├── sakura-context/           # 压缩、token 计数、memory
│   ├── sakura-mcp/               # MCP 客户端
│   ├── sakura-plugin/            # 插件加载器、WASM
│   ├── sakura-skill/             # Skill 加载器
│   ├── sakura-session/           # JSONL + SQLite + 恢复
│   ├── sakura-hook/              # Hook、ContextInjector、Verifier
│   ├── sakura-sandbox/           # OS 沙盒封装
│   ├── sakura-config/            # TOML 配置 + profile
│   ├── sakura-proto/             # 线类型 + 不变量 enum
│   ├── sakura-util/              # 叶工具
│   ├── sakura-test-harness/      # 测试辅助
│   ├── sakura-worktree/          # git2 worktree CRUD
│   ├── sakura-registry/          # agent registry (fs2 lock)
│   └── sakura-task/              # Task / ContextManifest / TaskStore
├── crates-wasm/
│   └── sakura-plugin-sdk/        # WASM 插件 SDK
├── docs/                         # 本套设计
├── examples/
└── xtask/
```

**依赖方向(权威定义,所有其他文档必须一致)**:

```
sakura-cli
   ├──> sakura-tui
   │       └──> sakura-sdk ──> sakura-agent (必需)
   │       └──> sakura-pipeline (pipeline feature)
   ├──> sakura-pipeline (pipeline feature)
   │       ├──> sakura-agent
   │       ├──> sakura-task
   │       ├──> sakura-worktree
   │       ├──> sakura-registry
   │       └──> sakura-proto
   └──> sakura-agent (必需)

sakura-agent
   ├──> sakura-provider (+ providers)
   ├──> sakura-tool (+ tools)
   ├──> sakura-permission
   ├──> sakura-context
   ├──> sakura-session
   ├──> sakura-hook
   ├──> sakura-skill
   ├──> sakura-plugin
   ├──> sakura-mcp
   └──> sakura-proto      # 可选的 PipelineContext 从这里来
sakura-agent 不依赖 sakura-pipeline、sakura-task、sakura-worktree、sakura-registry

sakura-hook
   ├──> sakura-task        # ContextInjector 读 task.json
   ├──> sakura-permission
   └──> sakura-proto

sakura-worktree  ──> git2, sakura-util
sakura-registry  ──> fs2, serde_json, sakura-util
sakura-task      ──> serde, chrono, sakura-util, sakura-proto
sakura-tool      ──> sakura-permission, sakura-sandbox, sakura-proto, sakura-util
sakura-tools-*   ──> sakura-tool, sakura-util
sakura-provider  ──> sakura-proto, sakura-util
sakura-provider-* ──> sakura-provider
sakura-mcp       ──> sakura-tool, sakura-util
sakura-plugin    ──> sakura-tool, sakura-hook, sakura-skill, sakura-util
sakura-permission ──> sakura-proto, sakura-util
sakura-context   ──> sakura-provider, sakura-proto, sakura-util
sakura-session   ──> sakura-proto, sakura-util
sakura-proto     ──> (叶)
sakura-util      ──> (叶)
```

**关键决策**(回应审查 §1):`sakura-pipeline` 依赖 `sakura-agent`,反向不成立。`sakura-agent` 接受 `Option<Arc<PipelineContext>>`,这个 `PipelineContext` 定义在 `sakura-proto`(它是纯数据类型,没有 pipeline 编排逻辑)。通过把"数据类型"和"编排逻辑"分开,保证依赖单向。

### 4.2 运行时拓扑

一个稳态 Sakura Code 进程的 tokio 任务树:

```
[主线程] tokio::runtime(multi_thread, N=min(8, num_cpus))
├── ui_task              (ratatui 渲染器)
├── input_task           (阻塞 stdin 读 → mpsc)
├── agent_task           (QueryEngine::run_session())
│   ├── turn_task[N]     (每个 submit 一个)
│   │   ├── provider_stream_task
│   │   ├── tool_exec_pool (JoinSet)
│   │   └── hook_dispatch_task
│   └── subagent_task[N] (每个 fork 出的 subagent 拥有自己的 QueryEngine)
├── mcp_task[N]          (每个 MCP server 一个)
├── session_writer_task  (批量 flush JSONL + SQLite)
├── hook_runner_pool     (外部命令 hook)
├── pipeline_task[N]     (每个活跃流水线一个,由 sakura-pipeline 拥有)
│   ├── phase_runner     (当前 phase 的 QueryEngine 包装)
│   ├── ralph_verifier   (check phase 的验证循环)
│   └── worktree_keeper
└── telemetry_task       (OTLP 导出,可选)
```

任务间数据**只**通过 `tokio::sync::{mpsc, oneshot, watch, broadcast}` 流动。共享状态要么是 (a) 不可变 `Arc<T>`,要么是 (b) `Arc<RwLock<T>>` 并在每个 struct 上明文记录锁 scope。永远不在长运行 stream 适配器里 `.clone()` 然后 `.lock()`——那个模式会和 provider stream 产生优先级反转。

### 4.3 分层控制流(单轮)

```
用户输入(文本 + 附件)
          │
          ▼
┌─────────────────────────┐
│ sakura-cli / sakura-tui │
│ 产出:UserPrompt         │
└──────────┬──────────────┘
           │ mpsc::Sender<UserPrompt>
           ▼
┌──────────────────────────────────────────────────────────────┐
│ sakura-agent::QueryEngine::submit_message                    │
│  1. 展开 slash 命令(SlashRegistry)                           │
│  2. 附加文件(@paths),跑 UserPromptSubmit hook              │
│  3. 持久化 user message 到 session                            │
│  4. 发出 SystemInitMessage(tool/mcp/model/skill 快照)        │
│  5. spawn turn_task                                           │
└──────────┬───────────────────────────────────────────────────┘
           │ SubmitArgs
           ▼
┌──────────────────────────────────────────────────────────────┐
│ turn_task::run()        (一次循环迭代 = 一次 API 调用)         │
│  a. pre_api_trim(messages) → micro/collapse/compact          │
│  b. 按 role + capability + cost 解析 provider                 │
│  c. provider.chat(request) → Stream<ChatEvent>               │
│  d. for chunk in stream:                                     │
│       • TextDelta → 转发到 UI                                 │
│       • ToolUseStart → StreamingToolExecutor.start(...)      │
│       • ToolUseEnd   → 等结果,追加到 messages                 │
│       • Thinking     → 转发到 UI(如启用)                     │
│       • StopReason   → 退出                                   │
│  e. 中止时:                                                   │
│       • cancel_token.cancel()                                │
│       • 排空 StreamingToolExecutor,发出合成错误               │
│  f. 若无 tool_use 且 stop_reason != tool_use:                │
│       • 跑 Stop hook                                          │
│       • 返回结果并退出                                          │
│  g. 否则:进入下一轮迭代                                         │
└──────────┬───────────────────────────────────────────────────┘
           │
           ▼ Stream<SessionEvent>
┌──────────────────────────────────────────────────────────────┐
│ sakura-tui / sakura-sdk 消费者                                │
│  • TUI 渲染增量 token                                          │
│  • SDK 发出 NDJSON 帧                                          │
│  • Session writer 在后台持久化                                 │
└──────────────────────────────────────────────────────────────┘
```

### 4.4 分层控制流(多 Agent 流水线,修订版)

```
User: sakura plan --name X --type Y --requirement Z
      │
      ▼
┌─────────────────────────────────────────────────────────────┐
│ sakura-cli::commands::plan                                   │
│  1. 解析参数                                                   │
│  2. 创建 Task 对象(status=planning, dir=.sakura/tasks/...)   │
│  3. 实例化 AiPlanAgent(role-based provider)                 │
│  4. plan_agent.evaluate(&requirement) → RequirementVerdict   │
│  5. 若 Reject:写 REJECTED.md,exit 1                         │
│  6. 若 Accept:plan_agent.execute_plan 创建 prd.md、jsonl 等  │
│  7. task_store.update(&task.id, |t| ...) (fs2 lock+rename)   │
└──────────┬──────────────────────────────────────────────────┘
           │
           ▼
User: sakura start .sakura/tasks/02-03-user-auth
      │
      ▼
┌─────────────────────────────────────────────────────────────┐
│ sakura-cli::commands::start                                  │
│  1. WorktreeManager.create(branch) → 创建 worktree           │
│  2. 复制 .env、.sakura/developer.toml 等(配置的 copy 列表)    │
│  3. 不复制 task.json(在主 repo 留单一权威源)                  │
│     写 .sakura/.current-task-ref (内容:task 绝对路径)        │
│  4. 跑 post_create hooks(pnpm install 等)                   │
│  5. PipelineEngine.new(task, worktree, registry)             │
│     默认模式:直接 run_to_completion(不 spawn dispatch agent) │
│     兼容模式(--dispatch-compat):spawn dispatch agent          │
│  6. 打印 PID、session_id、恢复命令                             │
└──────────┬──────────────────────────────────────────────────┘
           │
           ▼ PipelineEngine::run_to_completion (default mode)
┌─────────────────────────────────────────────────────────────┐
│ Pipeline 循环:                                                │
│  for phase in def.phases:                                     │
│    (PhaseStateOwner = PipelineEngineOnly)                     │
│    state.advance(&def)                                        │
│    save_task_json_with_lock()                                 │
│    emit PhaseStarted event                                    │
│    若 CreatePr / RecordSession:跑脚本(sakura-cli 内部函数)   │
│    否则:                                                      │
│      role = phase.agent_role()                                │
│      context = prepare_context(role)  // 读 jsonl、prd.md     │
│      phase_runner = PhaseRunner::new(                         │
│         engine: QueryEngine::new(config_for_role(role)),      │
│         phase_ctx: PhaseContext { ... },                      │
│      )                                                        │
│      registry.add_agent(phase_runner.handle()).await?         │
│      phase_runner.run().await?   // 内部跑 QueryEngine        │
│      registry.remove_by_id(phase_runner.handle().id).await?   │
│      emit PhaseCompleted event                                │
└─────────────────────────────────────────────────────────────┘
           │
           ▼ (每个 PhaseRunner 内部跑 QueryEngine,走单轮控制流)
┌─────────────────────────────────────────────────────────────┐
│ QueryEngine::run_session → 标准 agent loop                    │
│   但有 pipeline_ctx(PipelineContext from sakura-proto):       │
│   • PreToolUse hook (RustHook impl of ContextInjector)        │
│     → 对 Task 工具改写 prompt 注入完整 context                  │
│     → **不直接写 task.json** ,而是发 PhaseAdvanceRequest        │
│       给 PipelineEngine,由 engine 决定是否 advance            │
│   • SubagentStop hook (RustHook impl of RalphVerifier)        │
│     → 跑 verify 命令或检查 completion markers                   │
│     → 不通过则 Deny,强制 agent 继续                            │
└─────────────────────────────────────────────────────────────┘
```

**关键变化**(相较原版):

- Hook 不再直接调 `task_store.advance_to_role()`。它**观察并请求**,具体的 phase 推进由 `PipelineEngine` 完成(保证 `PhaseStateOwner::PipelineEngineOnly`)。
- `task.json` 留在主 repo,不复制进 worktree(单一权威源)。
- 默认不 spawn dispatch agent。Rust 编排 QueryEngine,不需要 AI 来调度。

### 4.5 配置模型

三层,后面的覆盖前面的,显式 override 永远赢:

1. **内置默认**。编译进二进制。
2. **用户配置**。`~/.sakura/config.toml` 加 `~/.sakura/profiles/*.toml`,由 `--profile` / `SAKURA_PROFILE` / 用户配置里的 `default_profile` 选择。
3. **项目配置**。项目 root 下的 `.sakura/config.toml` + `.sakura/settings.local.toml`,从 `$CWD` 往上走。
4. **环境变量**。`SAKURA_*`,自动 kebab-to-snake 映射。
5. **CLI flag**。最终 override。

配置快照在进程生命周期内不可变。重载需要重启——除了 skill/rule/command(通过 `notify` watcher 文件系统变化热重载)。

**路径展开规则**(本次新增,回应审查 §12.4):所有配置值里的路径必须通过 `sakura_config::paths::expand_path` 展开。规则:

- `~` 或 `~/...`:展开到 `$HOME`
- `$VAR` 或 `$VAR/...`:展开环境变量(缺失则报错,不静默替换为空)
- 其他:原样保留(可能是相对路径)

**新增**:`worktree.yaml`(`.sakura/worktree.yaml`)是**流水线专用**配置,由 `sakura-worktree` 读取。结构扩展如下:

```yaml
worktree_dir: ../sakura-worktrees

# 创建 worktree 时复制的文件(小文件,保护敏感信息)
copy:
  - .env
  - .env.local
  - .sakura/developer.toml

# 可选:复制整个目录(大文件,如 node_modules)
# 默认空。填充后可选择 copy / hardlink / bind_mount(仅 Linux)
copy_dirs:
  - path: node_modules
    strategy: hardlink     # copy | hardlink | bind_mount
  - path: .venv
    strategy: copy

post_create:
  - pnpm install --frozen-lockfile

verify:                     # Ralph Loop 的全局验证命令
  - pnpm lint
  - pnpm typecheck

# 某个 phase 的专用验证(覆盖 verify)
verify_per_phase:
  check:
    - pnpm test
  finish:
    - pnpm build
    - pnpm test:e2e

# 环境变量模板
env:
  NODE_ENV: development
  SAKURA_WORKTREE: "1"

# 失败处理
on_failure:
  post_create: abort        # abort | warn | skip
  verify: retry_twice       # abort | warn | retry_once | retry_twice
```

### 4.6 与 Claude Code 资产的兼容性

Claude Code 现有用户有我们想尊重的投入:

- **`.claude/skills/`、`.claude/commands/`、`.claude/agents/`** 在启动时可以由 `sakura claude-compat` 命令**一次性迁移**到 `.sakura/` 对应位置。运行时**不**直接读 `.claude/` 的 hook 配置(原因见 §4.8)。
- **`CLAUDE.md`** 以相同语义加载(多级合并、`@include`、frontmatter)。也支持 `SAKURA.md`,它优先。
- **MCP 配置 `~/.claude/settings.json`** 只读 `mcpServers` 键(我们不解释 Claude 的其他设置)。
- **`claude code` 子命令**。我们有 `sakura claude-compat` 子命令打印迁移清单;不静默伪装成 `claude`。

### 4.7 与 Trellis 资产的兼容性

虽然 Sakura 不运行 Trellis 的 Python 脚本,但 Trellis 项目可以**迁移**到 Sakura:

- `.trellis/tasks/<MM>-<DD>-<slug>/` 目录结构被 `sakura-task` 识别(也支持 `.sakura/tasks/` 的等价结构)。
- `task.json` schema 兼容(多一个字段少一个字段不崩,但 Sakura 会补全缺失字段并写回)。
- `*.jsonl` 上下文清单格式兼容。
- `worktree.yaml` 格式向上兼容(新增字段对旧格式不破坏)。
- `.claude/agents/*.md` 的 dispatch/plan/implement/check/debug/research 被 Sakura 的迁移命令识别。

**迁移命令**:`sakura migrate-trellis` 把 `.trellis/` 的关键数据迁到 `.sakura/`,保留 git 历史。

### 4.8 与其他 AI 工具共用同一项目的边界(本次新增)

当同一项目既用 Claude Code 又用 Sakura,或者既用 Trellis 又用 Sakura,需要明确边界:

1. **运行时不动态跑他人的 hooks**。比如 Claude Code 的 `.claude/hooks/inject-subagent-context.py` 期望 stdin 是 Claude 特定协议。Sakura 跑这个 hook 会传错格式的 stdin,导致 bug。Sakura 的 `sakura claude-compat` 把这种 hook 转换为 Sakura 原生的 `ContextInjector` 配置,或者告诉用户手动 port。
2. **Sakura 对 `.claude/` / `.trellis/` 的态度是迁移源,不是运行时依赖**。运行时 Sakura 只看 `.sakura/`。
3. **如果用户明确要求运行时兼容**,可以用 `--claude-compat-hooks`(不推荐),但这是 "use at your own risk",没 SLA。

这保证 Sakura 的行为可预测:项目状态由 `.sakura/` 决定,不受其他工具配置的隐式影响。

## 5. 非功能性需求

### 5.1 性能预算

| 指标 | 预算 | 测量 |
|---|---|---|
| 冷启动到 REPL prompt | ≤ 200 ms | 在冷 page cache 上 `perf stat sakura --version; sakura <<<"/quit"` |
| 热启动 | ≤ 50 ms | 同上,第二次调用 |
| 提交后首 token 时间 | ≤ 250 ms + 网络 RTT | provider 返回第一个 delta |
| 流吞吐 | ≥ 400 tokens/s 渲染 | UI 不给 provider 回压 |
| Ctrl-C 到干净退出 | ≤ 500 ms | 中止所有 tool,flush session,退出 |
| 内存,空闲 REPL | ≤ 60 MB RSS | 空闲 5 min 后 `ps -o rss` |
| 内存,活跃 200 轮 session | ≤ 400 MB RSS | 包括 session cache、skill 索引等 |
| **流水线启动** | ≤ 1 s | `sakura start` 到第一个 agent spawn |
| **worktree 创建** | ≤ 2 s | `git worktree add` + 复制文件(不含 post_create) |
| **Ralph Loop 单次迭代** | ≤ 5 s | 执行 verify 命令(不含 agent 执行) |
| **Hook 单次调用** | ≤ 1 ms (Rust) | Rust trait 调用(对比 Trellis Python fork ~50 ms) |

### 5.2 可靠性预算

- **SIGKILL 后 session 丢失**:零轮,≤ 1 条在飞 tool 输出。JSONL 每条 assistant 消息或每 2 s(先到先 flush),`fsync_policy` 由用户选。
- **Provider 5xx 恢复**:3 次带抖动的指数退避(base 500 ms、factor 2、max 16 s),然后 fallback provider,然后告诉用户。
- **Context 耗尽**:在尝试压缩前绝不报错。只有 `collapse_drain_retry` 和 `reactive_compact_retry` 都失败才抛 `ContextExhausted`。
- **流水线故障恢复**:
  - agent 崩溃:registry 标记死亡,保留 worktree,用户可以 `sakura resume <id>`。
  - 某 phase 超时:状态保留(`state.current` 不变),用户可以选择重试或跳过(`sakura retry-phase` 或 `sakura skip-phase`)。
  - Ralph Loop 达到上限:允许停止但标记告警,用户需要手动处理。
  - `task.json` 并发写冲突:fs2 文件锁 + temp-rename 保证不损坏。
- **Registry 跨进程读写一致性**:fs2 锁;`add`/`remove` 是 exclusive lock,`load` 是 shared lock,保证不读到半写状态。

### 5.3 安全姿态

- **`Bash` 默认拒绝**。每条命令由 Bash 分类器(基于 AST,不 shell 出去)分类为只读/破坏性/危险。破坏性需要 prompt。危险拒绝——除非 `--danger` flag 设置**且** rule 文件允许。
- **路径规范化**。每个文件系统 tool 都规范化路径(`..`、symlink)并拒绝权限 scope 外的路径。
- **三层隔离**(修订,代替原"OS 保证"):
  - **策略层**:`sakura-permission` 对 `Agent`/`Task` 工具计算 `DelegatedCapability`,限制子 agent 的 tool 集、写路径、网络。
  - **路径层**:`check_write(path)` 强制 path 必须 starts_with 当前 agent 的 worktree。跨 worktree 写入硬拒。
  - **沙盒层**(可选):Linux 构建用 landlock + seccomp 把 Bash spawn 的任何子进程限制在项目目录 + `$TMPDIR` + 当前 worktree。macOS 用 `sandbox-exec -f` 加生成的 profile。Windows 上 NoOp(所以 `BypassPermissions` 在 Windows 上拒绝启用)。
- **Secret 扫描**。tool 输出扫描已知密钥形状(AWS key、GitHub PAT、GCP service account JSON),在送给模型前打上墓碑(tombstone)。插入 `SecretsRedacted` 通知。
- **默认无遥测**。`SAKURA_TELEMETRY=1` 选择加入。即使加入,任何 prompt 或代码内容都不离机——只有匿名错误签名和延迟直方图。
- **Worktree 策略隔离**:每个 agent 一个 branch、一个 worktree、一个 PID。**隔离靠 permission/path/sandbox 三层**,不靠 OS 默认文件权限(同 Unix user 下默认可见)。

### 5.4 可访问性

- 屏幕阅读器:每个 TUI 元素有语义标签。内联 diff 用 `{+...+}` / `{-...-}` 标记,屏幕阅读器能解析;视觉高亮是叠加的,不是替代。
- 颜色:默认色盲友好调色板;`--no-color` 剥离 ANSI。尊重 `NO_COLOR` 环境变量。
- 动画:无不请自来的动画;spinner 可以用 `ui.spinner = "off"` 关闭。

## 6. 和 Claude Code 的关键差异(以及为什么)

| # | Claude Code 模式 | Sakura Code 变化 | 为什么 |
|---|---|---|---|
| 1 | 消息是带字符串判别符的 TypeScript 联合 | 带类型 variant 的 Rust enum | 编译期穷举 |
| 2 | `query.ts` 是 1729 行嵌套 async generator | 拆成 `TurnRunner` + `StreamMultiplexer` + `RecoveryPipeline`,每个 ≤ 500 行 | 可读、可单测 |
| 3 | auto-compact 和 micro-compact 共享微妙状态 | 压缩是纯函数 `(Messages, Budget) → (Messages, Boundary)`;由独立的 `CompressionPlanner` 决策 | 可测、可预测 |
| 4 | fallback provider 需要手撕 signature 块 | provider 通过 trait 暴露 `fn scrub_for_fallback(msgs)`;loop 通用调用 | 对新 provider 可扩展 |
| 5 | 权限管道是 300 KB 手写 bash 解析 | Rust AST 解析器(`conch-parser`)+ 声明式 rule DSL(toml) | 可维护,少零日 |
| 6 | 插件加载器动态 import `.js` | WASM 组件(`wasmtime` + `wit-bindgen`) | 沙盒化、跨平台 |
| 7 | subagent 通过全局状态共享 session | subagent 收到带显式 capability 的 `DelegatedCapability` handle | 消除意外的父子耦合,权限链闭合 |
| 8 | session 存储是单一 176 KB 文件 | 拆:JSONL 用于回放,SQLite(FTS5)用于搜索,无 rocksdb | 更简单仍快 |
| 9 | 多 agent 用 `.tasks/` JSON 文件加随意锁 | `.sakura/swarm/` 用 SQLite(WAL + BEGIN IMMEDIATE)原子 claim;`.sakura/tasks/` 独立用于流水线 | 并发安全不靠 flock 诡术,且短任务板和长任务分家 |
| 10 | feature flag 用自定义 `feature()` 宏 + GrowthBook | 编译期 `#[cfg(feature = "…")]` + 运行时 flag 在 config | Rust 标准习语 |
| 11 | React Ink + 100+ 组件 | ratatui + ~20 widget | 零件更少 |
| 12 | `WebFetch` / `WebSearch` 绑进二进制 | 可插拔:默认内置,通过 `[web_fetch]` 配置换 | 公司代理后的用户常要自定义 |
| 13 | hook 命令字符串在用户 shell 跑 | 除非 `hook.trusted = true`,否则 hook 命令在和 `Bash` 相同沙盒跑;Rust hook(ContextInjector / Verifier)是 `RustHook` trait 的特化 | hook 不该是提权梯子;统一接口 |
| 14 | 成本跟踪是全局累加器 | `CostBudget` 树,根在 session,按 subagent 继承,按 phase 汇总 | 按 subagent / phase 预算执行 |
| **15** | **没有原生多 Agent 流水线;`AgentTool` 是后来加的** | **Phase Pipeline 是一等类型;`sakura-pipeline` crate 就是它** | Trellis 证明流水线是长任务的正确抽象 |
| **16** | **hook 只能改行为,不能重写 prompt** | **`ContextInjector`(RustHook 特化)在 PreToolUse 时改 Task prompt** | Trellis 的 Python hook 证明这个模式有效 |
| **17** | **AI 自称"lint 通过"就算通过** | **`RalphVerifier`(RustHook 特化)在 SubagentStop 时跑 verify 命令** | AI 会撒谎;外部验证无法撒谎 |
| **18** | **多 agent 互相踩踏** | **每个 agent 独立 worktree + branch + 策略/路径/沙盒三层隔离** | `git worktree` + 显式 permission 约束 |

## 7. 和 Trellis 的关键差异(以及为什么)

| # | Trellis 模式 | Sakura Code 变化 | 为什么 |
|---|---|---|---|
| 1 | 14 个平台 × 14 个 configurator + CLIAdapter | 单一 Rust 二进制;无 CLI adapter | Sakura 本身就是 AI 编码 CLI |
| 2 | Python runtime(~9246 行) | 全 Rust crate | 启动更快、类型更安全、无 Python 依赖 |
| 3 | Python Hook(每次 fork ~50ms 开销) | Rust trait 内联调用(~1 μs) | 性能提升 ~50 倍,而不是泛泛的"10 倍" |
| 4 | 自写简单 YAML 解析器(不支持锚点) | `serde_yaml`(完整特性) | 能处理真实世界 YAML |
| 5 | registry.json 无锁 | `fs2::FileExt::lock_exclusive` 文件锁 + temp-rename | 并发安全 |
| 6 | 命令行 `git worktree add` | `git2` crate 原生调用(spawn_blocking) | 静态链接,无外部依赖 |
| 7 | dispatch agent 读 task.json 手动调度 | `PipelineEngine` 原生编排;dispatch agent 是 `--dispatch-compat` 的 opt-in 兼容层 | 不需要 AI 来做调度,直接 Rust |
| 8 | `.developer` 是 shell `name=xxx` 格式 | `.sakura/developer.toml` 标准 TOML | 类型一致、易扩展 |
| 9 | 不支持 Windows 的 Python 某些情况会崩 | 跨平台一等公民 | Rust 天生跨平台 |
| 10 | `.trellis/` 和 `.claude/` 分开 | `.sakura/` 统一 + **迁移**兼容 `.claude/` 和 `.trellis/` | 单一信息来源;运行时只看 `.sakura/`(§4.8) |

### 7.1 在 Trellis 之上的新增

Sakura 相对 Trellis 有几个结构性新增,而不只是"换个语言重写":

1. **Delegated 权限模型**:Agent/Task 工具有显式 `DelegatedCapability`,而不是让子 agent"自由使用父工具"。
2. **PhaseStateOwner 不变量**:只有 PipelineEngine 写 `task.json` 的 phase 字段。Hook 改为发 `PhaseAdvanceRequest` 事件。
3. **单一 task.json 权威源**:不复制到 worktree。worktree 用 `.current-task-ref` 指针。
4. **可观测性 snapshot**:`Task.current_observability` 字段暴露运行时状态给 `sakura status`。

## 8. 词汇表

- **Turn**(轮)——一次 agent loop 遍历:一次模型调用加上它的 tool 执行。
- **Session**(会话)——共享状态(消息历史、tool、permission、cost、memory)的一系列轮。
- **Subagent**(子 agent)——一次性子 agent,有自己的 session,向父返回 summary。
- **Teammate**(队友)——常驻进程内(或子进程内)agent,带 mailbox。
- **Swarm**(蜂群)——磁盘支持的任务板,多个 agent 原子 claim 任务(`.sakura/swarm/`)。
- **Hook**(钩子)——在定义的生命周期点调用的外部命令或 RustHook trait 实现。
- **Skill**(技能)——带 YAML frontmatter 的 markdown 文档,按需注入 system prompt。
- **Rule**(规则)——`.sakura/rules.toml` 式文件里的一行,告诉权限系统如何处理某模式。
- **Compact boundary**(压缩边界)——消息历史中的一个标记,之前的内容不进入后续 API 调用。
- **Microcompact**(微压缩)——对超大 tool result 的 per-message 头+尾+摘要截断,不调用 API。
- **Provider**(供应商)——一个 LLM 后端(Anthropic、OpenAI、Gemini、Ollama、OpenRouter、自定义 HTTP)。
- **Model ID**(模型 ID)——像 `anthropic/claude-opus-4-7` 这样唯一标识 provider+model 的字符串。
- **Role**(角色)——逻辑模型槽:`plan`、`main`、`implement`、`verify`、`finish`、`research`、`debug`、`advisor`、`haiku_summary`。agent loop 在调用时把 role 解析到 provider。
- **Scope**(作用域)——传给 subagent 的能力包:`{cwd, read_paths, write_paths, network, shell, budget, tools}`。
- **Delegated Capability**(委托能力)——Agent/Task 工具启动子 agent 时授予的一次性能力包;权限系统把它当一个独立的审批对象。
- **Phase**(阶段)——流水线中的一步:Research、Plan、Implement、Check、Finish、CreatePr(6 个 canonical phase)。
- **Pipeline**(流水线)——一组按顺序(1.0)或 DAG(1.2)执行的 phase,完整覆盖一个长任务。
- **Worktree**(工作区)——`git worktree` 创建的独立 checkout,每个 agent 一个。
- **Registry**(注册表)——`.sakura/workspace/<dev>/.agents/registry.json`,存所有活跃 agent 的 PID/worktree/task_dir。带 fs2 文件锁。
- **Task**(任务)——一个长任务单元,在 `.sakura/tasks/<MM>-<DD>-<slug>/` 下有自己的目录,包含 `task.json` 和各 agent 的 `.jsonl` 上下文清单。
- **Context Manifest**(上下文清单)——JSONL 格式文件(`implement.jsonl`、`check.jsonl` 等),声明某 agent 需要什么文件作为上下文。
- **Ralph Loop**(Ralph 循环)——check agent 必须通过 verify 命令或 completion marker 才能停止的外部验证循环。
- **Plan Verdict**(规划裁决)——plan agent 对需求的评估结果:`Accept` 或 `Reject(reason)`。
- **PhaseStateOwner**(Phase 状态所有者)——运行时不变量常量,编译期保证只有 `PipelineEngineOnly` 能写 `task.json` 的 phase 字段。Hook 等只能请求。
- **TaskSourceOfTruth**(Task 权威源)——运行时不变量常量,定义 `RepoTaskDir`(主 repo 的任务目录)为唯一写点,worktree 里不复制 task.json。

## 9. 本文档集的组织方式

- `00-overview.md`(本文件)——最高层次的 why、what、how,以及**运行时不变量**(§14)。
- `01-agent-loop.md` ——`QueryEngine`、`TurnRunner`、流式、中止、恢复。
- `02-model-providers.md` ——trait、适配器、能力协商、fallback。含 role-based 路由。
- `03-tool-system.md` ——`Tool` trait、注册表、执行、`StreamingToolExecutor`。含 Task/TaskOutput/TaskStop 三件套和 Delegated 副作用。
- `04-context-management.md` ——微压缩、collapse、session summary、memory 目录、JSONL context injection。
- `05-permissions.md` ——管道、模式、规则、沙盒集成、DelegatedCapability。
- `06-mcp.md` ——协议、传输(LSP-style framing)、tool 桥、OAuth。
- `07-multi-agent.md` ——subagent、teammate、swarm、mailbox、任务板 + Phase Pipeline。
- `08-session-memory.md` ——JSONL、SQLite、FTS5、恢复、memory 文件、task 持久化。
- `09-plugins-skills.md` ——插件加载器、WASM、skill、slash command、hook(统一 RustHook)、Agent 定义。
- `10-tui.md` ——ratatui 布局、widget、主题、Pipeline 面板、Ralph Loop 显示。
- `11-cli-config.md` ——argv 解析、TOML schema、profile 合并、流水线子命令。
- `12-project-structure.md` ——每个 crate 的完整 Cargo.toml、feature 矩阵、体积预算分档。
- `13-implementation-plan.md` ——阶段、里程碑、风险、done 标准(含 invariant tests)。
- `14-trellis-analysis.md` ——Trellis 深度分析 + **不应直接内化的机制**批判。
- `15-fusion-design.md` ——Trellis + Claude Code 融合设计,含运行时不变量章。
- `16-review.md` ——GPT-5.4 审查报告(archival)。
- `17-review-response.md` ——对审查的独立评估与修订计划(archival)。

每份文档可以被拥有该模块的工程师独立阅读,但也作为一本书的章节——交叉引用显式带章节号。没有文档手摆另一个;当一个类型跨边界使用时,它在 `sakura-proto` 定义,在相关文档记录。

## 10. 开发原则(给实现者)

1. **小 commit、先写测试**。每个 PR ≤ 500 行 diff 否则拆。每个新公共函数至少一个单元测试或一个集成测试。
2. **禁 `unwrap`、禁 `panic!`**。应用边界用 `anyhow::Result`,库错误用 `thiserror`。仅在"已证明不会失败"的情况用 `unwrap` 并留注释解释证明。
3. **`clippy::pedantic` 开启**。例外白名单在 `Cargo.toml` 显式。
4. **`cargo fmt` 强制**。CI 在 diff 上失败。
5. **快路径有 benchmark**。轮循环里的任何东西都有 `criterion` benchmark;任何超过 10% 的回归 CI 失败。
6. **unsafe 跑 `miri`**。任何 unsafe 块有 `miri` 测试。
7. **实验性代码用 feature flag**。`#[cfg(feature = "swarm")]` 直到稳定。
8. **向后兼容契约**。`sakura-proto` 类型有版本;破坏性变化升主版本并加迁移。
9. **文档即代码**。每个公共类型有 `///` 文档;`cargo doc --no-deps --all-features` 必须无告警通过。
10. **多 Agent 代码必须有集成测试**。用 `sakura-test-harness` 提供的 fake provider 跑完整流水线——plan → research → implement → check → finish → create-pr。不能只靠单元测试覆盖。
11. **Hook 和 verifier 的错误不应当吞**。任何 Hook/verifier 失败必须 `tracing::error!` 并在 `sakura status` 里可见。
12. **运行时不变量测试**。每个 PhaseStateOwner 等 enum 有 invariant test,任何新 variant 必须更新所有 match,由 Rust 编译器强制。
13. **背压策略矩阵测试**。mpsc channel 满时的行为(drop old / block / error)必须在单测里明确。

## 11. 1.0 成功标准

Sakura Code 1.0 在下列条件满足时发布:

- 所有主要目标(§3.1)实现并测试。
- 新用户能 `curl -sSL install.sakura.sh | sh; sakura` 并在 60 s 内在 Mac 或 Linux 上进入工作 REPL。
- 测试套件在 macOS 14+、Ubuntu 22.04+、Windows 11、Rust stable + beta + nightly 上通过。
- `sakura bench` 报告所有性能预算在参考 laptop(M3 Pro、16 GB)上达成。
- **运行时不变量测试全部通过**(§14 定义的四个 enum 的所有 match 都完整覆盖)。
- **self-hosting 测试通过**:Sakura Code 用自己修 Sakura repo 里一组标记好的真实 GitHub issue,无人值守,**≤ 10 分钟模型时间**。
- **流水线 self-hosting 测试通过**:用 `sakura plan` + `sakura start` 跑完一整条流水线修一个 bug,从 plan 到 create-pr,**≤ 30 分钟**。
- 文档覆盖安装、第一次 session、自定义 provider、MCP 设置、插件开发、skill、rule、多 Agent、流水线、Ralph Loop、Worktree 管理、故障排查、**迁移路径(从 Claude Code / Trellis)**、**Delegated 权限模型**。
- 第三方插件参考(示例 WASM 插件 + 示例 MCP server + 示例 skill 包)发布到 marketplace repo。
- 零已知高严重性安全问题。
- **Invariant 测试通过**:phase 状态机不可逆转、Hook 修改后权限重分类、task.json 并发更新、registry 跨进程读写、MCP framing / notification / concurrent request、Agent/Task delegated permission、worktree 单一权威源。

锚点总览完成后,下一份文档(`01-agent-loop.md`)深入系统心脏:流式轮循环、中止语义、恢复管道。它也解释**单轮循环如何嵌入到多 Agent 流水线**——这是本次融合设计的关键交叉点。

## 12. 关键设计决策的权衡分析

### 12.1 为什么引入 Phase Pipeline 作为一等概念?

**替代方案 A**:保持 Claude Code 风格的"用户每轮给个 prompt",依赖 skill/slash command 来"模仿"流水线。

**替代方案 B**:只提供底层 API(fork subagent、teammate、swarm),让用户在外部用脚本拼流水线。

**选择 C(Phase Pipeline 一等)**:直接在 crate 层面提供 `sakura-pipeline`,流水线是类型、不是约定。

**理由**:

- Trellis 的存在**本身就证明**了方案 B 是需要的——它就是用 Python 脚本从外部拼 Claude Code。
- 但 Trellis 的痛点也证明了方案 B 的**代价**:Python 启动慢、类型不安全、跨平台坑多。
- 把流水线吸收进核心,可以获得两个好处:(1) 类型安全——Phase enum 编译期穷举;(2) 性能——无进程间通信开销。
- 缺点:增加核心复杂度。但流水线其实和既有的 session 引擎是**组合关系**——一个流水线由 N 个 session 组成——不会显著复杂化既有代码,只要边界清晰。

**审查担心的反驳**:审查说"把流水线内化会增加可维护性债务"。是的,会增加。但不内化的代价(通过外部脚本拼胶水)更大——Trellis 的 9246 行 Python 就是证据。Rust 类型系统让我们把"胶水代码"变成"编译期穷举的类型约束",这是净收益。

### 12.2 为什么 ContextInjector 是 RustHook 的特化而不是独立 trait?

**替代方案 A**(原设计):`ContextInjector` 是独立 trait,`HookRegistry` 额外注册。

**替代方案 B**(审查建议):统一用 `Hook` trait,让 Modify 能返回"改写 prompt"。但 Hook 的 Modify 是改整个 tool_args,不是只改 prompt。

**选择 C(修订方案)**:`ContextInjector` 是 `RustHook` trait 的一个 impl,返回新的 `HookOutcome::ModifyPrompt(String)` variant。

**理由**:

- 统一机制,减少代码路径。
- `HookOutcome` 比 `HookDecision` 更富,覆盖 `Allow/Block/ModifyInvocation/ModifyPrompt/VerifierDeny` 五种可能。
- 所有 Hook 注册走同一个 registry,顺序明确。
- `SakuraContextInjector::events()` 返回 `&[PreToolUse]`,只有 tool 匹配 Task/Agent 时才调用 `inject()`。

### 12.3 为什么 Ralph Loop 有最多 5 次迭代的上限?

**替代方案 A**:无上限,信任 verify 命令总会失败或成功。

**替代方案 B**:上限设为 3。

**替代方案 C**:上限可配置。

**选择 C**:默认 5,可通过 `.sakura/config.toml` 的 `[ralph_loop] max_iterations` 调整。

**理由**:

- 无上限会导致"无限循环"——如果 verify 命令本身有 bug(比如某个测试不稳定),会永远跑不完。
- 3 次在实践中经常不够——用户报告过需要 4 次才修干净 lint。
- 5 是 Trellis 的经验值,保留作为默认。
- 可配置给重度用户自由。

### 12.4 为什么 Worktree 默认在 `../sakura-worktrees/` 而不是 `.sakura/worktrees/`?

**替代方案**:把 worktree 放在项目内的 `.sakura/worktrees/`。

**选择**:放在项目外的 `../sakura-worktrees/`(和 Trellis 相同)。

**理由**:

- 很多工具会递归扫描项目目录(grep、rg、find、IDE 搜索)。worktree 放在项目内会让这些工具把同一份代码算多次,污染搜索结果。
- 项目外的 worktree 避免这个问题。
- 项目的 `.gitignore` 也不会意外忽略 worktree。
- 代价:用户看起来项目目录"外面"多出东西。但这是约定,用户可以改。

**补充(修订)**:审查指出 worktree 的 `node_modules` 磁盘成本很大。本次新增 `copy_dirs.strategy` 配置,允许用户选 `hardlink` 或 `bind_mount` 代替 `copy`,降低磁盘占用。

### 12.5 为什么引入 `sakura-task` 独立 crate?

**替代方案**:把 Task 相关类型放到 `sakura-session` crate。

**选择**:独立 `sakura-task`。

**理由**:

- Task 和 Session 是**不同的概念**:Session 是一次 AI 对话,Task 是一个长期的工作单位。一个 Task 可能跨多个 Session。
- 独立 crate 让 `sakura-task` 可以被 `sakura-cli`(跑 task CRUD)、`sakura-pipeline`(编排流水线)、`sakura-hook`(读 jsonl)共用,不必拖 `sakura-session` 的大量依赖。
- Trellis 的 `task.py` 和 `add_session.py` 分开也是类似逻辑。

### 12.6 为什么默认不用 dispatch agent?

**替代方案 A**(Trellis 式):`sakura start` spawn 一个 dispatch agent,让它顺序调用 Task(implement) → Task(check) → ...。

**选择 B**:默认 `PipelineEngine` 直接编排 PhaseRunner,不 spawn dispatch agent。`--dispatch-compat` 是 opt-in。

**理由**:

- Trellis 用 dispatch agent 是因为它是"外部编排"——Trellis 不在 Claude Code 内部,无法直接调用。
- Sakura 是 AI CLI 本身,PipelineEngine 就在同一进程里,可以直接调用 `PhaseRunner::run()`,不需要一个 AI agent 来做调度。
- 不 spawn dispatch agent 省 1 个 Opus 调用的钱(约 $0.50/任务)。
- 但保留 `--dispatch-compat`,因为:(a)调试时有用,能看到 dispatch 思路;(b)某些复杂场景(动态决定下一 phase)需要 AI 判断。

## 13. 读者指南

### 13.1 如果你是新来的工程师

读这份文档(00)→ §14(运行时不变量)→ 15(融合设计,理解当前选择)→ 17(本次修订的原因)→ 01(agent loop 基础)→ 07(多 Agent,理解流水线)→ 12(项目结构,挑你要开发的 crate)→ 你对应模块的文档。

### 13.2 如果你从 Claude Code 迁移过来

读 00 第 6 节(和 Claude Code 的差异)→ 读 02(模型 provider,学角色路由)→ 读 07(新的多 Agent 模型)→ 读 15(融合的具体取舍)→ 00 §4.8(和 Claude Code 的共存边界)。

### 13.3 如果你从 Trellis 迁移过来

读 00 第 7 节(和 Trellis 的差异)→ 读 14(Trellis 分析,验证我们理解对了,包括**不应直接内化的部分**)→ 读 15(融合设计,看怎么搬迁概念)→ 读 07 + 04 + 08(Sakura 如何表达 Trellis 的核心概念)。

### 13.4 如果你在评估要不要用 Sakura

读 00 第 1-3 节(意图和目标)→ 读 00 第 5 节(非功能性需求)→ 读 13(实施计划,看时间线)→ 试跑 quickstart。

---

## 14. 运行时不变量(本次修订新增的核心章节)

**本节是项目的宪法**。这四个 enum 定义了整个系统的权威源和所有权规则,所有其他文档必须遵守。任何改动必须:

1. 修改本节
2. 修改 `sakura-proto` 里对应的 enum 定义
3. Rust 编译器强制更新所有 `match` arm
4. CI 静态 assertion 通过

### 14.1 PhaseStateOwner

```rust
/// 定义了谁有权写 task.json 的 `current_phase` 字段。
///
/// 这个 enum 只有一个 variant。之所以是 enum 而不是 newtype,是为了让
/// 未来可能的扩展(比如引入 "ManualOverride" variant)必须修改这个定义,
/// 触发全局 `match` 更新。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseStateOwner {
    /// 只有 PipelineEngine 能写。
    ///
    /// 其他想写的组件(Hook、CLI 子命令)必须通过 PhaseAdvanceRequest
    /// 发给 PipelineEngine,由 engine 决定是否执行。
    PipelineEngineOnly,
}
```

**强制机制**:`TaskStore::update` 的签名要求传入一个 `authorized_by: PhaseStateOwner` 参数。任何 caller 想改 `current_phase` 字段必须显式声明 `PhaseStateOwner::PipelineEngineOnly`——这让代码审查时很容易发现非法改动。

### 14.2 TaskSourceOfTruth

```rust
/// 定义了 task.json 的权威存储位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSourceOfTruth {
    /// 唯一权威:主 repo 的 .sakura/tasks/<dir>/task.json。
    RepoTaskDir,
    // 未来可能的 variant(不在 1.0 中):
    // RemoteTaskServer(Url),
}
```

**强制机制**:`TaskStore::get_by_dir` 在 worktree 内调用时,会检测 cwd 是否在 worktree 路径下。如果是,它通过 `.current-task-ref` 找到主 repo 的 task.json,而不是在 worktree 内找。worktree 里**没有** task.json,尝试写入会 panic(编程错误)。

### 14.3 AgentEmbedding

```rust
/// 定义了 QueryEngine 的嵌入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentEmbedding {
    /// REPL 模式,无 pipeline_ctx。
    Interactive,
    /// 流水线里一个 phase 的执行。pipeline_ctx.is_some() 必为 true。
    PipelinePhase,
}
```

**强制机制**:`EngineConfig::embedding: AgentEmbedding` 是必填字段。`QueryEngine::new(cfg)` 在 `cfg.embedding == PipelinePhase` 但 `cfg.pipeline_ctx.is_none()` 时返回 `Err(EngineError::InconsistentEmbedding)`。

### 14.4 HookEffect

```rust
/// Hook 执行后能产生的效果类型。
#[derive(Debug, Clone)]
pub enum HookEffect {
    /// 只观察,不改变任何状态。
    ObserveOnly,
    /// 改写 tool 参数(包括 prompt 或其他字段)。
    RewriteInvocation(ToolInvocation),
    /// 请求 PipelineEngine 推进 phase(不直接写 task.json)。
    RequestPhaseAdvance(PhaseAdvanceRequest),
    /// 发射 phase 观察事件(给 tracing / TUI)。
    EmitObservation(PhaseObservation),
    /// 阻止某个操作(比如 verifier deny)。
    Block(String),
}

/// Hook 请求的 phase 推进。
pub struct PhaseAdvanceRequest {
    pub task_dir: PathBuf,
    pub new_phase: Phase,
    pub reason: AdvanceReason,
}

pub enum AdvanceReason {
    SubagentInvoked(AgentRole),     // Trellis 风格:AI 调用 Task(implement),Hook 观察到
    UserCommand,                    // 用户显式 /advance
    ScriptPhaseCompleted,           // create-pr phase 脚本跑完
}
```

**强制机制**:`RustHook::handle()` 的返回类型是 `Result<HookEffect, HookError>`。Hook **不能**直接调用 `TaskStore::update` 写 `current_phase`;只能返回 `RequestPhaseAdvance`,由 `PipelineEngine::process_hook_effect` 决定是否执行。这把 Hook 从"状态改写者"降级为"事件观察/请求者",严格执行 `PhaseStateOwner::PipelineEngineOnly`。

### 14.5 这四个不变量的约束效应

有了这四个 enum,下列之前模糊的场景变得严格可判定:

| 场景 | 之前 | 现在 |
|------|------|------|
| AI 调 Task(implement) 后谁写 phase | Hook 直接写 task.json | Hook 返回 `RequestPhaseAdvance`,engine 写 |
| worktree 里的 agent 怎么读 task | 复制一份 task.json(双写源) | 通过 `.current-task-ref` 反向到主 repo |
| QueryEngine 知不知道自己在 pipeline 里 | 字段是 Option,语义不清 | `AgentEmbedding` enum 明确 |
| Hook 改了 args 后会不会重新权限检查 | 不一定 | `HookEffect::RewriteInvocation` 由 engine 处理,明确 re-classify |

### 14.6 这些不变量的测试

`tests/invariants/` 目录有针对这四个不变量的 property-based tests:

```rust
// tests/invariants/phase_state_owner.rs

#[tokio::test]
async fn hook_cannot_write_phase_directly() {
    let store = SakuraTaskStore::new(tmp_path);
    let task = store.create(req).await.unwrap();

    // 尝试不经过 PipelineEngine 直接写 phase
    // 这个 API 签名要求显式 authorized_by 参数
    let result = store.update(&task.id, PhaseStateOwner::PipelineEngineOnly, |t| {
        t.state.current = 5;
        Ok(())
    }).await;
    assert!(result.is_ok());

    // Hook 的 handle() 只能返回 HookEffect,不能拿到 store
    let hook = TestHook::new();
    let effect = hook.handle(event).await.unwrap();
    match effect {
        HookEffect::RequestPhaseAdvance(_) => { /* OK */ }
        HookEffect::ObserveOnly => { /* OK */ }
        _ => panic!("hook should only observe or request, not act"),
    }
}
```

这样任何未来的重构如果破坏了不变量,编译失败或测试失败立即暴露。

---

有了 §14 的运行时不变量作铁锚,下一份文档(`01-agent-loop.md`)进入系统核心:流式轮循环、中止语义、恢复管道,以及——**单轮循环如何作为流水线的基本单元**(并严格遵守 `AgentEmbedding` 不变量)。
