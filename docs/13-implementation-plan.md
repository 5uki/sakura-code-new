# 13. Sakura Code · 实施计划

本文档把前面所有设计综合成一个分阶段构建计划,带里程碑、依赖、风险和 Done 标准。是工程路线图的骨干。

**本次修订要点**(回应 `16-review.md` §13 与 `17-review-response.md` §14):

1. **Phase 0 / Phase 1 明确拆分且不重叠**(§2-§3):Phase 0 **Bootstrap** 只做 workspace skeleton、sakura-proto(含运行时不变量)、sakura-util、CI、xtask;Phase 1 **Pipeline Foundation** 做 sakura-task / sakura-pipeline / sakura-worktree / sakura-registry 核心类型。
2. **LSP / 远程 session / Notebook 移出 1.0**(§13):它们是 1.1-1.2 的内容,`Phase 11: Beta Hardening` 只做 1.0 必需的强化。
3. **时间估算诚实化**(§15):"最小 33 周,典型 44 周,含 25% buffer"。Phase 结束加显式 go/no-go 决策点。
4. **风险表新增 4 个最大雷**(§17):phase 状态双权威、MCP framing 错误、Agent/Task 权限洞、task.json 双写、worktree 磁盘爆炸。
5. **Done 标准分两档**(§16):`demo`(happy path 跑通)和 `invariant`(架构不变量测试全过)。`cargo test` 必须全绿才算 phase 结束。
6. **里程碑改为"关闭架构风险"**(§19):M1 关闭 crate 依赖环、M2 关闭 phase 状态双写、M3 关闭 delegated permission hole、M4 再做真实 MCP/插件/TUI。这是对审查建议的落实。
7. **测试策略显式**:每个 phase 结束的 Done 标准都要求对应的 invariant tests 通过(00 §14、`tests/invariants/`)。

---

## 1. 总体路线图

```
阶段 0:Bootstrap                        2 周  (无代码债基石)
阶段 1:Pipeline Foundation              3 周  (不变量 + 基础 crate)
阶段 2:Provider Layer                   3 周  (多 provider + role routing)
阶段 3:Tool System                      3 周  (含 Delegated SideEffects)
阶段 4:Permission Pipeline              3 周  (含 Delegated Capability)
阶段 5:Context Management               2 周  (含 ContextInjector 统一)
阶段 6:Session Persistence              2 周  (JSONL + SQLite FTS5)
阶段 7:MCP Client                       3 周  (LSP framing + OAuth)
阶段 8:TUI Alpha                        3 周  (脏检测 + PipelineUiSnapshot)
阶段 9:Multi-Agent Full Integration     4 周  (Ralph Loop + Plan Agent)
阶段 10:Plugins, Skills, Hooks          3 周  (WASM + RustHook 统一)
阶段 11:Beta Hardening                  3 周  (性能、安全审计、文档)
阶段 12:1.0 Release                     2 周  (self-hosting、发布流水线)
----------------------------------------
总计最少:36 周(约 8.3 个月)
典型估算:44 周(约 10 个月,含 25% buffer)
```

审查原估 33 周,本次加到 36 周最少,因为:

- Phase 1 从 Phase 0 拆出,独立 3 周(原版 Phase 0 同时做 workspace 和 pipeline 骨架,太赶)。
- Phase 4 从 2 周加到 3 周(Delegated Capability 实现量被低估)。
- Phase 7 从 2 周加到 3 周(MCP framing + OAuth + 三种传输的契约测试工作量不小)。
- Phase 9 从 3 周加到 4 周(Plan Agent 的 LLM prompt 调优、jsonl 生成逻辑通常需要多迭代)。
- Phase 11 从 4 周降到 3 周(LSP / 远程 / Notebook 移出,减工作量)。

**里程碑策略(见 §19)**:每个 phase 结束必须关闭某个架构风险,而不是"再加一个功能"。

## 2. Phase 0:Bootstrap(2 周)

**目标**:workspace 可 `cargo check`,CI 绿,不变量 enum 已就位。没有任何业务逻辑。

**范围**:

1. `Cargo.toml` workspace(12 §2 的完整清单)
2. 每个 crate 的 `Cargo.toml` 和 `src/lib.rs`(空或 pub use 骨架)
3. `sakura-proto`:
   - `invariants.rs`:**PhaseStateOwner、TaskSourceOfTruth、AgentEmbedding、HookEffect** 四个 enum(00 §14)
   - `identity.rs`:SessionId、TurnId、MessageIdx、ToolUseId、TaskId
   - `phase.rs`:Phase(6 variant)、AgentRole、ModelRole(含 Finish variant)——只 enum,不 impl
   - `event.rs`:SessionEvent 全量 variant 定义(stub,字段齐全,行为为空)
   - 其他类型 stub
4. `sakura-util`:基础工具(path、slug、env、retry backoff、rate limit)
5. `sakura-config`:
   - `paths::expand_path` 完整实现(11 §9.6)
   - TOML 加载骨架(`Config::builtin` + `merge` 基础)
6. `sakura-cli`:
   - `main.rs` + clap Parser(11 §13 的完整定义,但每个子命令 `unimplemented!()`)
7. `xtask`:
   - `cargo xtask build/check/size/check-dag/check-invariants` 骨架
8. CI GitHub Actions(12 §9 的完整 workflow 文件)
9. `deny.toml` + `rustfmt.toml` + `clippy.toml`

**Done 标准**:

| 标准 | 类型 | 检查命令 |
|------|------|---------|
| `cargo check --all-targets` 成功 | demo | `cargo check` |
| `cargo fmt --check` 通过 | demo | `cargo fmt --check` |
| `cargo clippy --all-targets --all-features -- -D warnings` 通过 | demo | `cargo clippy` |
| CI 绿(所有矩阵组合) | demo | GitHub Actions status |
| `cargo xtask check-dag` 无环 | invariant | `cargo xtask check-dag` |
| Phase enum 有 6 variant,AgentRole 有 7 variant | invariant | `tests/invariants/phase_enum_shape.rs` |
| PhaseStateOwner 只有 `PipelineEngineOnly` | invariant | `tests/invariants/phase_state_owner.rs` |
| `cargo doc --no-deps --all-features` 无 warning | demo | `cargo doc` |
| 二进制大小 core 档 ≤ 15 MB | demo | `cargo xtask size --profile core` |

**Go/No-go 决策**:Phase 0 结束后开团队会议,评估:

- 所有 Done 标准都通过 → 继续 Phase 1。
- CI 有偶发 flaky → 必须修 flake,否则延期。
- `cargo xtask check-dag` 报循环 → 阻塞,找出并修。

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| 依赖版本冲突(workspace 主依赖 vs 子 crate 本地) | 延期 | 所有依赖走 `workspace.dependencies`,子 crate 写 `dep.workspace = true` |
| edition 2024 不稳定特性 | 编译失败 | MSRV 锁 1.82,不用 experimental feature |
| git2 在 Windows CI 上编译慢 | CI 拖延 | `vendored-libgit2` + 缓存 target dir |

**时间**:2 周(10 个工作日)。

## 3. Phase 1:Pipeline Foundation(3 周)

**目标**:建立多 Agent 流水线的最小骨架,让后续所有功能都挂到这个骨架。**关键决策:Crate 依赖方向定死,运行时不变量可执行。**

**范围**:

### 3.1 sakura-task crate(~1 周)

- `Task` struct(08 §10.2 完整字段,含 `dir: PathBuf #[serde(skip)]` 和 `current_observability`)
- `TaskStatus`、`Priority`、`DevType`、`ObservabilitySnapshot`
- `TaskStore` trait(08 §10.3 完整方法,含 `authorized_by: PhaseStateOwner`)
- `SakuraTaskStore` 实现(fs2 file lock + temp-rename,08 §10.4)
- `ContextManifest` 加载(`load_strict` + `load_lenient`,04 §5.2)
- `current_ref.rs`:`.current-task-ref` 读写(绝对路径)
- Task CRUD 测试
- 并发更新竞争测试(proptest)

### 3.2 sakura-pipeline crate(~1 周)

- `Phase` enum 的 `impl`(`agent_role`、`index`、`default_timeout`)
- `PipelineDef` + `PhaseEntry`(07 §5.3)
- `PipelineState` + `advance`(只接受 `PhaseStateOwner` 授权)
- `AgentFactory` trait + `DefaultAgentFactory`(只有 mock 实现)
- `PipelineEngine::run_to_completion`(跑 mock factory 走完 6 phase)
- `PhaseRunner` stub(暂不包装真 QueryEngine,Phase 9 再做)
- `PipelineContext`(定义在 sakura-proto,此阶段只 stub)
- `process_hook_effect`:消费 HookEffect,只有 `RequestPhaseAdvance` 会改 phase
- 状态机不可逆转测试(进入 Check 不能回 Research)

### 3.3 sakura-worktree crate(~0.5 周)

- `WorktreeConfig` + YAML 解析(扩展 schema,11 §10)
- `WorktreeManager` CRUD(用 git2)
- `CopyStrategy`(copy / hardlink / bind_mount)的实现,bind_mount 仅 Linux
- Env 模板展开
- Verify per phase 运行器
- 本地 integration test(真实 git 操作,tempdir)

### 3.4 sakura-registry crate(~0.5 周)

- `Registry` + `AgentEntry`
- 带 fs2 文件锁的并发安全读写(shared lock 读,exclusive lock 写)
- `is_alive` 跨平台实现(Unix: kill(0),Windows: OpenProcess)
- `watch()` stream,用 notify 监听(10 §11.3)
- 并发写入 stress test(10+ 线程同时 add/remove)

### 3.5 sakura-cli 的 3 个 skeleton 命令(~0.5 周)

- `sakura plan`(**mock** plan agent,返回固定 Accept + 空 jsonl)
- `sakura start`(**mock**,只创建 worktree + 写 `.current-task-ref` + 启动 mock PipelineEngine)
- `sakura status`(读 registry 并打印)

### 3.6 sakura-agent 的 stub(~0.5 周)

- `AgentRole` enum(re-export from proto)
- `EngineConfig`(带 `embedding: AgentEmbedding` + `pipeline_ctx: Option<Arc<PipelineContext>>`)
- `QueryEngine::new` 只做字段校验(`embedding == PipelinePhase` 但 `pipeline_ctx.is_none()` 返回 err)
- **不跑真实 agent 逻辑**,只是骨架

### 3.7 sakura-hook 的 stub(~0.5 周)

- `RustHook` trait(09 §4.3)
- `HookRegistry` 骨架
- `SakuraContextInjector` stub(返回 `HookEffect::ObserveOnly`)
- `RalphVerifier` stub(总是返回 `HookOutcome::Allow`)

**Done 标准**:

| 标准 | 类型 | 检查命令 |
|------|------|---------|
| `sakura plan --name test --type backend --requirement "test"` 创建任务目录 | demo | 集成测试 |
| `sakura start .sakura/tasks/01-01-test` 创建 worktree + `.current-task-ref` | demo | 集成测试 |
| `sakura status` 列出 mock agent | demo | 集成测试 |
| 所有 crate `cargo test` 通过 | demo | `cargo test` |
| `TaskStore::update` 要求 `authorized_by: PhaseStateOwner` | invariant | `tests/invariants/phase_state_owner.rs` |
| worktree 内找 task.json 自动回 repo(TaskSourceOfTruth) | invariant | `tests/invariants/task_source_of_truth.rs` |
| 100 线程并发 `TaskStore::update` 无丢失更新 | invariant | `tests/concurrent/task_update.rs` |
| Registry 跨进程 add/remove 一致 | invariant | `tests/concurrent/registry.rs` |
| PipelineState 不可逆转(Check → Research 拒) | invariant | `tests/invariants/state_machine.rs` |
| Phase::agent_role() 覆盖所有 6 variant | invariant | 编译期穷举 |

**Go/No-go 决策**:

- 所有 invariant 测试通过 → 继续 Phase 2。
- task.json 并发测试有丢失 → 修 `SakuraTaskStore::update`,不进下一 phase。
- Registry watch() 在 CI 不稳定 → 用轮询 fallback(1 s),Phase 8 再修。

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| git2 的 worktree API 在某些 git 版本上不完整 | 0.5 周 | `spawn_blocking` 跑 `git worktree` 命令作为 fallback |
| fs2 文件锁在 Windows CI 行为和 Unix 不同 | 1 周 | 用 `RwLock` fallback 或自己 impl flock,加 Windows 专门测试 |
| bind_mount 在 Linux rootless 容器里不工作 | 0.3 周 | fallback=copy 默认,文档说明 |
| notify crate 在 macOS 有 FSEvents 延迟 | 0.5 周 | 加 1s 超时 + 轮询 fallback |
| Rust 的 spawn_blocking 队列在高负载下 starvation | 未知 | benchmark + 调整 `max_blocking_threads` |

**时间估计**:3 周(15 个工作日),2 人并行。

## 4. Phase 2:Provider Layer(3 周)

**目标**:实现 `ModelProvider` trait 和 Anthropic、OpenAI 适配器,支持 role-based 路由和 fallback。

**范围**:

1. `sakura-provider::ModelProvider` trait(02 §3.1 的扩展版)
   - `chat()` 方法返回 `Result<ChatStream, ProviderError>`
   - `complete_structured()` 方法带默认实现(02 §3.1)
   - `estimate_tokens` + `enforced_limit_tokens`(02 §3.4)
2. `ProviderRegistry` + role-based 路由
   - 使用 `Arc<ArcSwap<ModelRoleMap>>`(02 §3.5)
3. `sakura-provider-anthropic`:
   - Messages API 集成
   - Streaming(SSE)
   - Thinking 支持
   - `/v1/messages/count_tokens` 实现 `enforced_limit_tokens`
4. `sakura-provider-openai`:
   - Responses API + streaming
5. `ChatRequest` / `ChatEvent` 类型(02 §3.2-3.3,对齐 01 §3.6 的 SessionEvent 映射)
   - 特别:`ChatEvent::Error` 必须被 `StreamMultiplexer` 消费,不能沉默
6. Fallback 逻辑
   - `scrub_for_fallback`:剥离 signature block
   - 能力协商:provider 不支持某能力时 fallback
7. `CostTracker`(含 per-role / per-phase 聚合,02 §5)
8. `FakeProvider`(测试用,`sakura-test-harness` 提供)
9. Anthropic 和 OpenAI 的契约测试(可选手动跑)

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 能对 Anthropic 发一条请求并接收 stream | demo |
| 能对 OpenAI 发一条请求并接收 stream | demo |
| Fallback 逻辑在 FakeProvider 测试下通过 | demo |
| Role-based 路由:`/model plan=opus` → 下一轮用 Opus | demo |
| `ChatEvent::Error` 流内事件被 multiplexer 消费,不沉默 | invariant |
| 并发 `/model` 命令改 routes,正在跑的 turn 用旧 snapshot | invariant |
| `ModelRole::Finish` 和 `Verify` 独立槽位 | invariant |
| Cost 按 role 和 phase 聚合 | demo |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| Anthropic API 变更(schema) | 延期 1 周 | 锁 API version,契约测试每周跑 |
| OpenAI Responses API 预览期变化 | 延期 | 准备 Chat Completions API fallback 路径 |
| ArcSwap 和 async fn 的组合 UB | 线上 bug | miri 测试 + 实机 stress test |

**时间**:3 周。

## 5. Phase 3:Tool System(3 周)

**目标**:实现 `Tool` trait、内置工具、`StreamingToolExecutor`,含 **Delegated SideEffects**。

**范围**:

1. `sakura-tool::Tool` trait(03 §2 完整定义,含 `resource_key`)
2. `SideEffects` enum 含 `Delegated(DelegatedScope)`(修正审查 §4.2 的提权洞)
3. `ResourceKey` enum(03 §2)
4. `ToolRegistry`
5. 文件系统 tool(`sakura-tools-fs`):Read、Write、Edit、Glob、Grep、NotebookEdit
6. Shell tool(`sakura-tools-shell`):Bash、PowerShell、BashOutput、KillShell
   - `BashClassifier`(AST-based,03 §7)
   - `Sandbox` 骨架(landlock / seccomp / sandbox-exec / NoOp)
7. Web tool(`sakura-tools-web`):WebFetch、WebSearch
8. Util tool(`sakura-tools-util`):TodoWrite、AskUserQuestion、Skill、Sleep、ScheduleWakeup
9. Agent tool(`sakura-tools-agent`):Agent、Task、TaskOutput、TaskStop
   - `SideEffects::Delegated`
   - `TaskManager` 区分 `InProcess` vs `Subprocess`(03 §4.3)
   - Registry PID 只对 `Subprocess` 写(修正审查 §4.3)
10. `StreamingToolExecutor`(01 §7)
    - 并发控制使用 `resource_key` 分组
    - 取消、超时、进度事件
11. `ToolProgress` 事件
12. 每个工具的单元测试 + 集成测试

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 每个内置 tool 有单元测试 | demo |
| `Task` 工具能 spawn subagent 并返回 task_id | demo |
| `TaskOutput` 能 block 取结果 | demo |
| `Agent`/`Task` 的 `side_effects` 返回 `Delegated(scope)`,不是 `None` | invariant |
| `resource_key` 覆盖所有 stateful tool | invariant |
| `TaskBacking::InProcess` 不写 Registry PID | invariant |
| 权限检查只在 executor 层,Tool::run 不重复 check | invariant |
| 并发两个 Edit 同文件自动排队 | invariant |
| 并发两个 Edit 不同文件能并行 | demo |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| landlock 在某些内核版本不可用 | macOS/Linux 子集 | 运行时探测,fallback NoOp |
| Bash AST 解析器覆盖率不够 | 1 周 | 用 `conch-parser`,建语料库 |
| sqlx 不是这阶段所需,但 session crate 想要 | 依赖漂移 | Phase 6 再拉 sqlx |

**时间**:3 周。

## 6. Phase 4:Permission Pipeline(3 周)

**目标**:`PermissionPipeline` 完整实现,含 **DelegatedCapability** 审批路径。

**范围**:

1. `PermissionPipeline` + `PermissionResolver` trait
2. `ModeResolver` / `RulesResolver` / `SessionCacheResolver`
3. `PermissionSubject` 两种 variant:`DirectTool` 和 `DelegatedAgent`(05 §4)
4. `DelegatedCapability` 结构 + 审批流程(05 §6.2)
5. `Rule` / `RulesDB` + TOML 解析
6. `BashClassifier`(AST-based)
7. `Scope` + subagent 继承(子 scope ≤ parent scope)
8. `ShellPolicy` + `ShellClass` 正确类型化(05 §4,修正审查 §6.5)
9. `Sandbox` 实现:
   - Linux:`sakura-sandbox-landlock`(feature)
   - macOS:`sandbox-exec`(内置)
   - Windows:NoOp + 运行时 assertion(`BypassPermissions` 被拒)
10. 用户 prompt(通过 `mpsc` 给 TUI / CLI)
11. `BypassPermissions` + NoOp sandbox 的启动期检查(00 §2.5,05 §6.1)
12. Hook Modify 后的二次分类 + 双审计(05 §6.4)
13. Secret 扫描器(与 tool output stream 串接)

**Done 标准**:

| 标准 | 类型 |
|------|------|
| rule 匹配测试通过 | demo |
| Bash 分类器对典型命令分类正确 | demo |
| Plan 模式拒绝写操作 | demo |
| Scope 正确继承(子 ≤ 父) | invariant |
| `BypassPermissions` + NoOp 平台启动失败 | invariant |
| `DelegatedAgent` 审批路径端到端工作 | demo |
| Hook Modify 后权限重分类,审计记原始 + 修改后 hash | invariant |
| Secret 扫描命中 AWS key / GitHub PAT / GCP JSON | demo |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| landlock 规则过严导致 Bash 失败 | 调试时间 | 提供 `--permission-trace` 开关看拒绝原因 |
| Delegated scope 继承逻辑复杂 | bug 多 | proptest 随机生成 scope 组合 |
| Secret 扫描误报(截断 ~20 字符 API key) | UX 差 | 用高 confidence 模式,误报写入 `.sakura/secret-denylist` |

**时间**:3 周。

## 7. Phase 5:Context Management(2 周)

**目标**:压缩管道、memory、`ContextInjector` 统一。

**范围**:

1. `Compactor` + `CompressionPlanner`
2. `Microcompact` / `Collapse` / `SessionSummary` pass
3. `MemoryDir`(`~/.sakura/memory/`)
4. SessionStart memory 注入(作为 `MemoryInjector as RustHook`)
5. ★ **JSONL Context Manifest 加载**:
   - `load_strict`(流水线,坏行硬 error)
   - `load_lenient`(REPL,坏行 warn)
   - `InjectionMode` enum
6. ★ **`SakuraContextInjector`** 完整实现:
   - 作为 `RustHook` impl,`events() = &[PreToolUse]`
   - 对 Task/Agent 工具改写 prompt(返回 `HookEffect::RewriteInvocation`)
   - **不**直接写 task.json;只返回 `RequestPhaseAdvance` 事件
7. Token 预算和去重(`InjectionBudget`、`OverflowStrategy`)
8. 用 handlebars 写 prompt 模板(`.hbs` 文件)
9. 删除 `PreApiPipeline::ContextManifestPass`(统一到 Hook 侧)

**Done 标准**:

| 标准 | 类型 |
|------|------|
| Microcompact 对超大 tool result 生效 | demo |
| Session summary 成功 API 调用返回 boundary | demo |
| ContextInjector 读 jsonl 并改写 Task prompt | demo |
| `load_strict` 遇坏行返回 error | invariant |
| Context 注入的 token 用量受 `InjectionBudget` 约束 | invariant |
| `SakuraContextInjector` 不直接写 task.json(HookEffect::RequestPhaseAdvance) | invariant |
| PreApiPipeline 不再有 ContextManifestPass | invariant |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| handlebars 慢(rendering) | 轻微延迟 | 把 template 预编译到 `once_cell` |
| TokenCounter 近似偏差 20% | 预算误判 | 给 budget 留 10% safety margin |

**时间**:2 周。

## 8. Phase 6:Session Persistence(2 周)

**目标**:JSONL + SQLite FTS5 + 崩溃恢复。

**范围**:

1. `SessionWriter`(JSONL + SQLite FTS5)
   - `FsyncPolicy` 可配置(per_message / per_interval_2s / per_assistant_msg)
   - 不吞 flush 错误(审查 §9.3):所有 error `tracing::error!` + 发 metric
2. `SessionLoader`(resume)
3. 崩溃恢复(找最后完整行,孤儿 tool_use 标 cancelled)
4. `sakura session list/show/delete/search/resume/export` 子命令
5. TUI 的 session picker
6. SQLite 损坏时可以从 JSONL 重建(`sakura reindex`)
7. `SessionState.tools` / `mcp_servers` / `skills_active` / `system_prefix_overlay` 字段(08 §2.4,09 §10.2)

**Done 标准**:

| 标准 | 类型 |
|------|------|
| JSONL fsync 策略按配置生效 | demo |
| resume 后状态完全一致 | invariant |
| FTS5 搜索快(< 100 ms @ 10K message) | demo |
| 崩溃后重建最多丢 1 条未开始 tool result | invariant |
| `SessionWriter` flush 错误不吞,可观测 | invariant |
| SQLite 损坏能从 JSONL 重建 | demo |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| SQLite WAL 模式在 NFS 上有问题 | 用户报 bug | 文档明示不支持 NFS,改建议用 sync home dir |
| FTS5 索引膨胀(> 100K message) | 搜索慢 | tombstone 清理 + 按 session archive 分表 |

**时间**:2 周。

## 9. Phase 7:MCP Client(3 周)

**目标**:MCP 客户端完整实现,含 **LSP framing** 和 OAuth。

**范围**:

1. `Transport` trait + **LSP-style framing**(06 §7.1,修正审查 §7.1)
2. `McpConnection` 层(06 §7.2):
   - `pending: HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>`
   - `notif_tx: broadcast::Sender<JsonRpcNotification>`
3. Transport 实现:
   - stdio(含 framing)
   - SSE
   - HTTP(streamable JSON)
   - WebSocket
4. JSON-RPC 编解码
5. MCP 握手(initialize)
6. `tools/list`、`tools/call`、`resources/*`、`prompts/*`、`elicitation/create`
7. `McpToolBridge`(把 MCP tool 桥到 sakura Tool,带风险元数据)
8. `McpServerConfig` 完整字段(06 §7.3):
   - `command` / `args` / `env` / `url` / `headers` / `transport` / `oauth` / `allowed_tools` / `scope` / `risk_overrides`
9. `McpScope` 枚举(Session / Task / Phase)
10. 用户可声明 `risk_overrides` per tool pattern(06 §7.4)
11. `OAuthManager`
12. Elicitation 超时 + 取消(06 §7.5)
13. **契约测试**:跑真实 MCP server(github、linear),确保 framing、initialize、并发请求都过

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 能连接 GitHub MCP server | demo |
| 能调用 MCP tool 并收结果 | demo |
| OAuth 流程工作 | demo |
| stdio transport 用 LSP framing,不是 newline JSON | invariant |
| 100 并发请求无 response 错配 | invariant |
| Elicitation 5 分钟无响应自动 timeout | invariant |
| `risk_overrides` 正确影响权限分类 | invariant |
| `McpServerConfig` 的 Rust 类型与配置示例一字一致 | invariant |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| MCP 规范更新(SEP 变化) | schema 破坏 | 锁定 MCP spec 版本,必要时 fork |
| SSE 在代理后不稳定 | 用户报 bug | 提供 WS fallback,文档说明 |
| OAuth flow 在 headless 环境难做 | CI 卡住 | 支持 device flow + refresh token 持久化 |

**时间**:3 周。

## 10. Phase 8:TUI Alpha(3 周)

**目标**:REPL 可用 + Pipeline 面板 + 性能合格。

**范围**:

1. ratatui 渲染循环 + 脏检测(10 §11.2)
   - `State::consume_dirty()` 取代 16 ms 全量 draw
2. transcript / input / status 三面板
3. 语法高亮(syntect)+ diff 渲染(similar)
4. 键盘快捷键
5. ★ Pipeline 面板(订阅 `SessionEvent::PipelineUiSnapshot`,10 §11.4)
6. ★ Task 面板(registry watch)
7. ★ Ralph Loop 迭代显示
8. 主题系统(TOML 定义)
9. `sakura session` 的 picker
10. 错误区域(permission prompt、tool error)
11. 统一事件源:`SessionEvent` + `PipelineUiSnapshot` + `RegistryUiSnapshot`(10 §11.1)

**Done 标准**:

| 标准 | 类型 |
|------|------|
| REPL 日常可用 | demo |
| Pipeline 面板显示任务进度 | demo |
| 60 Hz 不卡(空闲 CPU < 5%) | demo |
| 脏检测:无事件时 0 redraw | invariant |
| 所有 UI 事件来自统一 `SessionEvent`/`PipelineUiSnapshot` | invariant |
| Registry 事件驱动(不轮询) | invariant |
| Windows Terminal 渲染无重大问题 | demo |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| syntect 启动慢(加载 sublime syntax) | 冷启动 +300 ms | lazy load,首次用时加载 |
| Unicode width 计算 bug(中日韩、emoji) | 渲染错位 | `unicode-width` + 测试语料 |
| Windows 终端颜色不一致 | UX 差 | 测 Windows Terminal + conhost,差的 fallback |

**时间**:3 周。

## 11. Phase 9:Multi-Agent Full Integration(4 周)★

**目标**:把所有流水线相关的 Hook、verifier、Plan Agent 真正实现出来,让流水线真能自动跑。**这是项目的"融合核心"**。

**范围**:

### 11.1 PhaseRunner 真实实现(~1 周)

- 包装 `QueryEngine`(pipeline_ctx 传入)
- 发 `PhaseStarted` / `PhaseProgress` / `PhaseCompleted` 事件
- 订阅 Hook 的 `RequestPhaseAdvance`,转交给 `PipelineEngine`
- 更新 `Task.current_observability`(原子写 task.json)
- `AgentEmbedding::PipelinePhase` 的强制校验

### 11.2 SakuraContextInjector 生产实现(~0.5 周)

- 对接 Plan / Research / Implement / Check / Finish 5 个 agent role
- 从 task dir 读 jsonl + prd.md + info.md
- 用 handlebars 渲染 implement.hbs / check.hbs 等
- 对 Task tool 改写 prompt
- 对 Agent tool 改写 capability + prompt

### 11.3 RalphVerifier 生产实现(~0.5 周)

- 读 `worktree.yaml` 的 verify / verify_per_phase
- 跑命令 → 取 exit code
- completion markers(grep "DONE"、check 标志)
- 失败则返回 `HookOutcome::VerifierDeny { reason, retry_iteration: N }`
- 达到 `max_iterations` 时返回 `Allow` 但发 `PhaseObservation::RalphMaxReached`
- Ralph state 文件 + fs2 lock 并发安全

### 11.4 PipelineAwareHookRegistry 融合(~0.5 周)

- 合并 ContextInjector 和 Verifier 进统一 HookRegistry
- PreToolUse / SubagentStop 时按注册顺序跑
- 多个 hook 对同一 event 的冲突解决:依次应用 effect,但 `Block` 短路

### 11.5 AiPlanAgent 完整实现(~1 周)

- `evaluate()`:用 Plan role LLM 评估需求
- `execute_plan()`:
  - 调 research agent(Sonnet)
  - 生成 implement.jsonl / check.jsonl / finish.jsonl / research.jsonl
  - 写 prd.md / info.md
- Reject 路径:写 REJECTED.md,更新 task.status

### 11.6 create-pr 命令完整实现(~0.5 周)

- 3 级后端:gh CLI、octocrab、MCP GitHub
- Submodule 处理(1.1 占位)
- octocrab 集成
- 前置条件强制(11 §5.5)

### 11.7 Agent Definition 加载(~0.5 周)

- `.sakura/agents/*.md` 格式(frontmatter + markdown)
- `.claude/agents/*.md` 兼容迁移

### 11.8 流水线端到端集成测试(~0.5 周)

- `tests/pipeline/happy_path.rs`:FakeProvider 下跑完 6 phase
- `tests/pipeline/plan_reject.rs`:写 REJECTED.md
- `tests/pipeline/ralph_loop.rs`:verify 失败阻止 stop
- `tests/pipeline/worktree_isolation.rs`:跨 worktree 写被拒
- `tests/pipeline/concurrent_tasks.rs`:2+ task 并行
- `tests/pipeline/observability.rs`:`current_observability` 正确更新

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 能从 `sakura plan` 一路跑到 `sakura create-pr`(FakeProvider) | demo |
| Plan 拒绝时正确退出并写 REJECTED.md | demo |
| Ralph Loop 在 verify 失败时正确阻止 check agent 停止 | demo |
| 所有 phase 的 context 注入正确 | demo |
| `Task.current_observability` 每次 tool 调用更新 | invariant |
| Hook 返回 `RequestPhaseAdvance`,不直接写 task.json | invariant |
| 流水线端到端集成测试全部通过 | invariant |
| 并发 2 task,互相 worktree 隔离,无 task.json 冲突 | invariant |
| `--dispatch-compat` 模式也能跑通 | demo |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| Plan Agent prompt 需要反复调 | 1-2 周延期 | 准备 baseline prompt + few-shot 语料,迭代 |
| Ralph Loop 假阳性(verify 命令本身有 bug) | 用户不爽 | max_iterations 安全网 + 日志显示 verify 输出 |
| FakeProvider 不够真实,集成测试过但真 LLM 跑不过 | 首发后 bug | 每周跑一次真 LLM smoke test |
| 并发测试 flake(race condition) | CI 不稳 | 用 deterministic time(tokio::test start_paused) |

**时间**:4 周(20 个工作日)。

## 12. Phase 10:Plugins, Skills, Hooks(3 周)

**目标**:用户扩展点全部就位。

**范围**:

1. Plugin 加载器 + WASM runtime(`plugin-wasm` feature)
2. Skill 加载器 + matcher
3. Slash Command 注册表 + 路径抽象
4. 完整的 Hook 系统:
   - Shell hook(外部命令)
   - Rust hook(RustHook trait)
   - ContextInjector / RalphVerifier / MemoryInjector / SessionStart injector 全部是 RustHook impl(09 §10.5)
5. `sakura plugin install` / `sakura skill list` 子命令
6. Marketplace 客户端(git 源)
7. 示例 plugin(WASM 组件 + skill 包 + hook 脚本)
8. `sakura claude-compat migrate` + `sakura migrate-trellis` 完整实现
9. Agent Definition 加载的错误类型独立(09 §10.3)

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 能加载示例 WASM plugin | demo |
| Skill matcher 正确触发 | demo |
| Hook 在正确时机跑 | demo |
| ContextInjector 和 RalphVerifier 是 RustHook impl(不是独立 trait) | invariant |
| `AgentDefinitionError` 独立于 `PluginError` | invariant |
| `sakura claude-compat migrate` 迁移 .claude/skills + .claude/commands + .claude/agents 成功 | demo |
| 运行时不跑 `.claude/hooks/`(除非 `--claude-compat-hooks`) | invariant |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| WASM 运行时大(~20 MB) | 体积超限 | feature flag `plugin-wasm`,default 不编译 |
| WASI 0.2(preview2)不稳定 | 插件 bug | 锁定 wasmtime version,每半年升级 |
| wit-bindgen 生成的代码 macro 太多 | 编译慢 | 预编译 wit 文件,产出 .rs |

**时间**:3 周。

## 13. Phase 11:Beta Hardening(3 周)

**目标**:1.0 必需的强化。**LSP / 远程 session / Notebook 从这里移除,进 1.x**(回应审查 §14.2)。

**范围**:

1. **所有 provider 都实现**(Gemini、Ollama、OpenRouter)——补齐 Phase 2 只做了 Anthropic/OpenAI 的遗漏
2. 性能优化(匹配 §5.1 预算)
   - 冷启动 ≤ 200 ms
   - 热启动 ≤ 50 ms
   - 首 token ≤ 250 ms + RTT
   - Pipeline 启动 ≤ 1 s
3. 安全审计
   - 外部审计(可选)或社区 audit
   - fuzz 测试(permission 规则、MCP framing、slug 解析)
4. 完整文档
   - User guide(基本使用、REPL 命令、配置)
   - Plugin author guide(WASM 插件开发)
   - Skill author guide
   - Pipeline guide(plan → start → create-pr)
   - Migration guide(from Claude Code / Trellis)
   - Security policy
5. CLI 体验打磨
   - `sakura doctor` 完整实现(11 §19)
   - 所有错误消息有 hint / 建议下一步
6. 无 unwrap / panic 审计(禁止除"已证明不会失败"之外的 unwrap)
7. `tracing` span 覆盖表完整(00 §2.4)

**移出**(到 1.1+):

- LSP 集成(`/lsp` 命令)
- 远程 session(WebSocket)
- Notebook 支持
- Voice mode 骨架

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 所有性能预算达成(bench 绿) | invariant |
| 零已知高严重性 issue | invariant |
| 文档覆盖所有 1.0 功能 | demo |
| `sakura doctor` 报告所有健康 | demo |
| 所有 5 个 provider 能跑 real-world prompt(手测) | demo |
| fuzz 24 小时无 crash | invariant |
| `cargo deny check` 绿(无漏洞) | invariant |
| Span 覆盖表里每项都在真实 trace 里出现 | invariant |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| 性能预算不达标 | 延期 | 每 Phase 末尾跑 bench,不让 regression 累积 |
| 发现高危安全洞 | 延期 | 外部审计在 Phase 11.1 启动,有足够时间修 |
| 文档写不完 | 延期 | 从 Phase 5 开始边写边审,不把文档堆到最后 |

**时间**:3 周。

## 14. Phase 12:1.0 Release(2 周)

**范围**:

1. `sakura doctor` 最终打磨
2. `sakura claude-compat` 迁移 checklist
3. `sakura migrate-trellis` 迁移命令
4. install script(`install.sakura.sh` + `install.sakura.ps1`)
5. Homebrew formula
6. Debian / Fedora 包
7. Windows MSI
8. 发布流水线(GitHub Release + crates.io + Homebrew + SBOM + cosign)
9. 第三方插件示例(WASM + MCP + skill 包)
10. **Self-hosting 测试**:
    - 基础:Sakura 用自己修 Sakura 的 10 个 issue
    - 流水线:`sakura plan` → `sakura start` → `sakura create-pr` 全自动修 bug

**Done 标准**:

| 标准 | 类型 |
|------|------|
| 所有平台能一键安装 | demo |
| Self-hosting 基础测试通过(≤ 10 分钟模型时间) | demo |
| **Self-hosting 流水线测试通过**:`sakura plan` → `sakura start` → `sakura create-pr`,全自动修一个 bug,≤ 30 分钟 | invariant |
| 公开发布(blog + Discord + HN) | demo |
| 所有 release artifact 签名 + SBOM | invariant |

**风险**:

| 风险 | 影响 | 缓解 |
|------|------|------|
| Homebrew formula 被拒 | 延期 | 准备 tap 作为 fallback |
| Windows MSI 签名证书问题 | 延期 | 提前申请 |

**时间**:2 周。

## 15. 时间总计(含 buffer)

**基础估算**(无 buffer):

| Phase | 周 | 累计 |
|-------|----|------|
| Phase 0 | 2 | 2 |
| Phase 1 | 3 | 5 |
| Phase 2 | 3 | 8 |
| Phase 3 | 3 | 11 |
| Phase 4 | 3 | 14 |
| Phase 5 | 2 | 16 |
| Phase 6 | 2 | 18 |
| Phase 7 | 3 | 21 |
| Phase 8 | 3 | 24 |
| Phase 9 | 4 | 28 |
| Phase 10 | 3 | 31 |
| Phase 11 | 3 | 34 |
| Phase 12 | 2 | 36 |

**最少 36 周(约 8.3 个月)**,假设 2 名工程师全职、无阻塞、无返工。

**典型估算**(含 25% buffer):

```
36 × 1.25 ≈ 45 周(约 10.5 个月)
```

**为什么加 25% buffer**:

- 审查 §14.3 指出原 33 周估算过于乐观,说实际会拉长 20-40%。
- 25% 是中位数,保留 Phase 2/Phase 7/Phase 9 各 +1 周的空间(最容易超时的几个)。
- 每 phase 结束的 Go/No-go 决策点允许把 buffer 动态分配——某 phase 提前,剩余 buffer 留给后面。

**压缩可能**:

- Phase 2/3 可并行(Phase 3 的 Tool trait 先出,Phase 2 的 provider 可同步做)→ 省 ~1 周
- Phase 5/6/7 可部分并行(不同开发者接不同 crate)→ 省 ~1-2 周
- 最多压缩到 **32 周**(6 个月),但需要 3 名工程师全职。

## 16. Done 标准(两档)

每个 phase 的 Done 标准分两档(回应审查 §14.5):

| 档位 | 含义 | 检验方式 |
|------|------|---------|
| **demo** | 能跑通 happy path | 人工运行示例 |
| **invariant** | 架构不变量测试全过 | `cargo test`(含 `tests/invariants/`) |

**`cargo test` 必须全绿才算 phase 结束**。关键 invariant tests(覆盖整个项目生命周期):

- `tests/invariants/phase_state_owner.rs`:Hook 不能直接写 phase
- `tests/invariants/task_source_of_truth.rs`:worktree 里没有 task.json
- `tests/invariants/agent_embedding.rs`:EngineConfig 校验一致性
- `tests/invariants/hook_effect.rs`:Hook handle() 只能返回 HookEffect
- `tests/invariants/state_machine.rs`:phase 不可逆转
- `tests/invariants/crate_dag.rs`:crate 依赖 DAG 无环
- `tests/permissions/delegated_capability.rs`:delegated permission 边界
- `tests/permissions/bypass_sandbox_guard.rs`:BypassPermissions + NoOp 启动失败
- `tests/permissions/hook_modify_reclassify.rs`:Hook Modify 后重分类
- `tests/concurrent/task_update.rs`:task.json 并发写无丢失
- `tests/concurrent/registry.rs`:registry 跨进程一致
- `tests/mcp/framing.rs`:MCP stdio LSP-style framing
- `tests/mcp/concurrent_requests.rs`:并发请求不错配
- `tests/mcp/elicitation_timeout.rs`:Elicitation 超时不死锁
- `tests/pipeline/*`:各种流水线场景

## 17. 关键风险与缓解(★ 新增 4 个最大雷)

**审查原版漏掉的 4 个最大雷**(回应审查 §14.4):

| 风险 | 影响 | 缓解 |
|------|------|------|
| **Phase 状态双权威导致 split-brain** | Phase 9 重做 | Phase 1 定死 `PhaseStateOwner::PipelineEngineOnly`,CI 加静态 assertion(`tests/invariants/phase_state_owner.rs`) |
| **MCP stdio framing 错误**(newline vs LSP-style) | Phase 7 翻车 | Phase 7.1 先过 MCP 官方 server contract test |
| **Agent/Task delegated permission 洞** | 安全事故 | Phase 3 加 delegated 权限测试;Phase 4 审批路径端到端测试 |
| **task.json 双写源**(主 repo + worktree) | 状态分叉 | Phase 1 定单一权威源(TaskSourceOfTruth::RepoTaskDir);Phase 9 的并发测试 |
| **worktree 磁盘爆炸**(10 worktree × 5 GB node_modules) | 本地开发卡死 | Phase 1 实现 `CopyStrategy::Hardlink` + `BindMount`;文档默认推荐 hardlink |

**其他风险表**(原有的,保留):

| 风险 | 影响 | 缓解 |
|------|------|------|
| git2 worktree API 不完整 | Phase 1 延期 | `spawn_blocking` 跑 `git worktree` 命令 fallback |
| Windows 进程检测复杂 | Phase 1 延期 | `winapi::OpenProcess + GetExitCodeProcess`,先简单后优化 |
| Anthropic API 变更 | Phase 2 | 监控 Changelog,契约测试每周跑 |
| Plan Agent 拒绝率高 | Phase 9 | 反复调 prompt,加 few-shot 示例 |
| Ralph Loop 假阳性(verify 命令 bug) | Phase 9 | `max_iterations` 安全网 + 日志 |
| WASM 运行时大(~20 MB) | Phase 10 | feature flag `plugin-wasm`,默认不编译 |
| TUI 在 Windows 终端不好看 | Phase 8 | 测 Windows Terminal,回落 conhost |
| 跨平台 notify 事件延迟 | Phase 8 / 1 | 加 1 s 轮询 fallback |
| OAuth 刷新令牌存储的安全 | Phase 7 | 用 keyring,macOS Keychain / Windows Credential Manager / Linux Secret Service |
| 测试 flake(并发 race) | 持续 | `tokio::test(start_paused = true)` + deterministic time |

## 18. 团队分工

**工程师 A**(后端/架构):
- Phase 0:workspace、sakura-proto、sakura-util(含运行时不变量)
- Phase 1:sakura-task、sakura-pipeline(PhaseRunner、PipelineEngine)
- Phase 2:sakura-provider + 适配器
- Phase 4:sakura-permission
- Phase 6:sakura-session
- Phase 7:sakura-mcp
- Phase 9:SakuraContextInjector、RalphVerifier、AiPlanAgent
- Phase 11-12:性能、文档、发布

**工程师 B**(工具/TUI/系统):
- Phase 0:CI、xtask
- Phase 1:sakura-worktree、sakura-registry、CLI skeleton
- Phase 3:sakura-tool 家族
- Phase 5:sakura-context
- Phase 8:sakura-tui
- Phase 10:sakura-plugin、sakura-skill、sakura-hook
- Phase 11-12:迁移命令、测试

**共同**:
- Phase 0 启动会、Phase 1 架构对齐、Phase 9 融合、Phase 11-12

## 19. ★ 里程碑(关闭架构风险,不只是加功能)

审查建议把里程碑改成"关闭架构风险",不是"再加一个功能"(回应审查 §14 后段):

### M1: Crate 依赖环已关闭(Phase 0 结束)

验证:

- `cargo xtask check-dag` 绿
- `sakura-agent` 编译时不链 `sakura-pipeline`(反过来可以)
- `sakura-proto` 没有任何 `sakura-*` 依赖

### M2: Phase 状态双写已关闭(Phase 1 结束)

验证:

- `tests/invariants/phase_state_owner.rs` 通过
- 代码里任何改 `task.state.current` 的地方都走 `TaskStore::update(id, PhaseStateOwner::PipelineEngineOnly, closure)`
- Hook 的 `handle()` 只能返回 `HookEffect`,拿不到 TaskStore
- **Grep 静态审计**:`rg "state.current\s*="` 只出现在 `sakura-pipeline::state`,不在 hook / cli

### M3: Delegated permission hole 已关闭(Phase 3-4 结束)

验证:

- `tests/permissions/delegated_capability.rs` 通过
- `Agent`/`Task` 工具的 `side_effects()` 返回 `Delegated(scope)`,不是 `None`
- 子 agent 的 `Scope` 被 parent 限制(proptest 随机生成 scope 组合)

### M4: task.json 单一权威源已关闭(Phase 1 结束)

验证:

- `tests/invariants/task_source_of_truth.rs` 通过
- worktree 里**没有** task.json
- `SakuraTaskStore::get_by_dir` 在 worktree cwd 下反向找到主 repo 的 task.json

### M5: MCP framing 正确(Phase 7 结束)

验证:

- `tests/mcp/framing.rs` 通过
- 能连接真实 MCP server(github、linear)
- 并发 100 请求无错配

### M6: Agent Loop 核心稳定(Phase 2-3 结束)

验证:

- REPL 可以和 Anthropic、OpenAI 交流
- 能跑文件编辑、shell 命令
- 取消语义:SIGINT 下所有 tool ≤ 500 ms 干净退出

### M7: TUI 可用(Phase 8 结束)

验证:

- 日常开发使用
- Pipeline 面板显示任务
- Windows Terminal 无重大问题

### M8: Pipeline Full(Phase 9 结束)★

验证:

- 完全自动跑流水线:plan → research → implement → check → finish → create-pr
- 真实修一个 bug(用 FakeProvider + mock verify)
- Ralph Loop 在 verify 失败时阻止 stop
- Plan agent 正确拒绝垃圾需求

### M9: Plugins Work(Phase 10 结束)

验证:

- WASM 插件可以加载、注册 tool
- Skill matcher 触发
- Hook 按时机运行(RustHook 统一)

### M10: 1.0 Ship(Phase 12 结束)

验证:

- 一键安装
- Self-hosting 流水线测试通过
- 文档齐全
- 第三方插件示例发布

**关键原则**:每个里程碑都有对应的 invariant test,里程碑不是"我觉得做完了",是"测试说做完了"。

## 20. 进度跟踪

每周五做一次 checkpoint:

1. 本周已完成任务数 / 计划任务数
2. 阻塞项清单(bug、外部依赖、设计歧义)
3. 风险状态更新(哪个风险已关闭,哪个新增)
4. 下周计划
5. 是否需要调整里程碑或 buffer 分配

**跟踪工具**:

- GitHub Projects(每个 Phase 一个 project,task 映射到 issue)
- `.sakura/spec/internal/progress.md`(写入 Sakura 自己的 spec——从 Phase 8 开始就是 self-hosting 的体现)
- 每周五 15 分钟 sync,不超时

## 21. 1.x 路线图(从 1.0 继承)

**1.1**(1.0 + 3-4 个月):

- Submodule 支持(monorepo 子模块独立 commit/push/PR)
- Linear 集成(自动同步 task 状态)
- **远程 session**(WebSocket,原计划 Phase 11)
- Self-hosting 的改进(Sakura 用 Sakura 开发 Sakura,持续优化体验)

**1.2**:

- **LSP 集成**(按需启动 rust-analyzer / gopls / pyright)
- **Notebook 表面**(ipynb 编辑 + Jupyter kernel 执行)
- Voice mode(Whisper + TTS)

**1.3**:

- 桌面应用壳(Tauri)
- DAG 流水线(支持 `implement-auth` 和 `implement-ui` 并行)

**1.4**:

- 类型状态 Pipeline(`Pipeline<Research>` / `Pipeline<Plan>`,编译期禁止非法转换)

**1.5**:

- 自托管 model routing(Ralph 支持 local 验证)
- 成本优化(cheap model 先跑、失败 fallback opus)

**2.0**:

- 重新评估,可能加入 agentic planning、自改进循环

**注**:审查 §14.2 指出 LSP / 远程 / Notebook 原本在 Phase 11 (1.0 前) 有冲突;本次修订明确移到 1.1-1.2。

## 22. 每个 Phase 的详细任务分解

### 22.1 Phase 0 详细任务

| # | 任务 | 估时 | 依赖 | 负责 |
|---|------|------|------|------|
| 0.1 | workspace Cargo.toml 骨架(12 §2) | 0.5d | - | A |
| 0.2 | sakura-util 基础工具 | 0.5d | 0.1 | A |
| 0.3 | sakura-proto::identity(SessionId/TurnId 等) | 0.5d | 0.1 | A |
| 0.4 | sakura-proto::invariants(四个 enum,00 §14) | 0.5d | 0.1 | A |
| 0.5 | sakura-proto::phase(Phase/AgentRole/ModelRole) | 0.5d | 0.4 | A |
| 0.6 | sakura-proto::event(SessionEvent 全量 stub) | 0.5d | 0.5 | A |
| 0.7 | sakura-proto 其他 stub 类型 | 0.5d | 0.5 | A |
| 0.8 | sakura-config::paths::expand_path + 测试 | 0.5d | 0.2 | B |
| 0.9 | sakura-config 加载骨架 | 0.5d | 0.8 | B |
| 0.10 | sakura-cli clap Parser(11 §13) | 1d | 0.9 | B |
| 0.11 | sakura-cli main + dispatch(unimplemented) | 0.5d | 0.10 | B |
| 0.12 | xtask::check-dag | 0.5d | 0.1 | B |
| 0.13 | xtask::check-invariants | 0.5d | 0.4 | B |
| 0.14 | xtask::size 骨架 | 0.5d | - | B |
| 0.15 | CI GitHub Actions(check/test/clippy/fmt) | 1d | 0.11 | B |
| 0.16 | deny.toml + rustfmt.toml + clippy.toml | 0.5d | - | A |
| 0.17 | Phase 0 集成测试 | 0.5d | 所有上述 | A+B |
| 0.18 | go/no-go 决策会议 | - | 所有 | A+B |

**Phase 0 总计 ~8.5 d(1.7 周)**,加 buffer 2 周。

### 22.2 Phase 1 详细任务

| # | 任务 | 估时 | 依赖 | 负责 |
|---|------|------|------|------|
| 1.1 | sakura-task::Task struct | 1d | Phase 0 | A |
| 1.2 | sakura-task::TaskStore trait + SakuraTaskStore | 2d | 1.1 | A |
| 1.3 | sakura-task::ContextManifest(strict/lenient) | 1d | 1.1 | A |
| 1.4 | sakura-task::current_ref 读写 | 0.5d | 1.1 | A |
| 1.5 | sakura-task::slug 生成 + 测试 | 0.5d | 1.1 | A |
| 1.6 | sakura-task 并发更新竞争测试 | 1d | 1.2 | A |
| 1.7 | sakura-registry::AgentEntry + RegistryFile | 1d | Phase 0 | B |
| 1.8 | sakura-registry::fs2 文件锁 | 1d | 1.7 | B |
| 1.9 | sakura-registry::is_alive 跨平台 | 1d | 1.7 | B |
| 1.10 | sakura-registry::watch() 用 notify | 1d | 1.8 | B |
| 1.11 | sakura-registry 并发 stress test | 1d | 1.9 | B |
| 1.12 | sakura-worktree::WorktreeConfig(扩展 schema) | 1d | Phase 0 | B |
| 1.13 | sakura-worktree::WorktreeManager CRUD | 2d | 1.12 | B |
| 1.14 | sakura-worktree::CopyStrategy(copy/hardlink/bind_mount) | 1d | 1.13 | B |
| 1.15 | sakura-worktree::env + verify_per_phase + on_failure | 1d | 1.13 | B |
| 1.16 | sakura-pipeline::Phase impl + default_linear | 0.5d | 1.1 | A |
| 1.17 | sakura-pipeline::PipelineState + advance | 1d | 1.16 | A |
| 1.18 | sakura-pipeline::AgentFactory trait + Default | 0.5d | 1.16 | A |
| 1.19 | sakura-pipeline::PipelineEngine(含 mock factory) | 2d | 1.17, 1.18 | A |
| 1.20 | sakura-pipeline::process_hook_effect | 1d | 1.19 | A |
| 1.21 | sakura-agent::EngineConfig + AgentEmbedding 校验 | 0.5d | Phase 0 | A |
| 1.22 | sakura-hook::RustHook trait + HookRegistry 骨架 | 1d | Phase 0 | B |
| 1.23 | sakura-cli::commands::plan(mock) | 1d | 1.2 | A |
| 1.24 | sakura-cli::commands::start(mock native) | 1d | 1.13, 1.19 | A |
| 1.25 | sakura-cli::commands::status(读 registry) | 0.5d | 1.7 | B |
| 1.26 | Phase 1 invariant 测试套件 | 2d | 所有上述 | A+B |
| 1.27 | Phase 1 集成测试 | 1d | 所有上述 | A+B |
| 1.28 | Phase 1 go/no-go 决策 | - | 所有 | A+B |

**Phase 1 总计 ~26d(5.2 周)**,但 A+B 并行能压到 3 周。

### 22.3 Phase 9 详细任务(融合核心)

| # | 任务 | 估时 | 依赖 |
|---|------|------|------|
| 9.1 | PhaseRunner 包装 QueryEngine + 事件发射 | 3d | Phase 1, Phase 2, Phase 3 |
| 9.2 | SakuraContextInjector 完整(5 agent roles) | 3d | 9.1, Phase 5 |
| 9.3 | prompt 模板(implement/check/debug/research/finish).hbs | 2d | 9.2 |
| 9.4 | RalphVerifier 完整(verify 命令 + completion markers) | 2d | Phase 3, 9.1 |
| 9.5 | Ralph state 文件 + 并发安全 | 1d | 9.4 |
| 9.6 | PipelineAwareHookRegistry 融合逻辑 | 2d | 9.2, 9.4 |
| 9.7 | AiPlanAgent::evaluate 逻辑 | 3d | Phase 2 |
| 9.8 | AiPlanAgent::execute_plan(含 research + jsonl 生成) | 3d | 9.7 |
| 9.9 | PlanAgent 拒绝路径 + REJECTED.md | 1d | 9.7 |
| 9.10 | create-pr 命令完整(gh/octocrab/mcp) | 3d | Phase 7 |
| 9.11 | create-pr 前置条件强制 | 0.5d | 9.10 |
| 9.12 | Submodule 处理(基础,1.1 扩展) | 1d | 9.10 |
| 9.13 | Agent Definition 加载(.sakura/agents/*.md) | 1d | Phase 1, Phase 10 准备 |
| 9.14 | task.current_observability 原子写 | 1d | 9.1 |
| 9.15 | 流水线端到端集成测试(6 个场景) | 4d | 所有上述 |

**Phase 9 总计 ~30.5d(6.1 周)**,但 A 独立做大部分,实际 4 周(20d)能做完,因为很多任务可以 2-3 天内 iterate prompt。

## 23. 内部使用(self-hosting)

从 **Phase 8 开始**,Sakura 团队内部用 Sakura 开发 Sakura。这是最好的 dogfooding——发现自己设计不合理的地方。

**具体路径**:

- Phase 8 结束后:日常开发用 REPL(而不是 IDE),用 `sakura -p` 脚本化任务。
- Phase 9 结束后:`sakura plan` + `sakura start` 用于真实 bug 修复。
- Phase 10 结束后:自己开发 sakura 的插件,用 `sakura plugin install`。
- Phase 11:完整 self-hosting,连文档都用 `sakura` 辅助写。

**观察**:Self-hosting 暴露的 bug 和设计问题比 CI 多 3-5 倍。Phase 8-12 的很多 iteration 来自这种真实使用。

## 24. 对齐设计文档

每次实现偏离原来的设计(docs/),必须:

1. 在 PR 里解释偏离原因
2. 更新对应 docs/(01-15)
3. 如果是大变化,开一个单独的 ADR(Architecture Decision Record,放在 `docs/adr/`)
4. 如果破坏了运行时不变量(00 §14),PR 必须 touch 所有相关 match arm(Rust 编译器强制),且 review 必须包含至少一位架构师

## 25. 外部沟通

- 每个 Phase 结束发一篇 blog(讲技术决策,不是 marketing)
- 每周在 Discord 开发更新
- 1.0 前邀请 alpha 测试者(50-100 人,封闭 beta)
- 1.0 发布:HN post + Rust subreddit + Anthropic Discord

## 26. CI 时长与 fast track

**CI 目标**:PR 级 CI ≤ 10 分钟,release CI ≤ 30 分钟。

**Fast track**(可跳过部分 CI 的条件):

- `docs/` only 改动:只跑 `cargo fmt --check` + `cargo doc`。
- `CHANGELOG.md` 改动:免测。
- `examples/` only 改动:跑 examples 编译,不跑主 workspace 测试。

**Slow track**(所有改动):

- `cargo fmt` + `cargo clippy` + `cargo test` + `cargo xtask check-dag` + `cargo xtask check-invariants`
- `cargo deny check`
- `cargo xtask size --profile default`(判断是否超预算)

## 27. 本文档位置

- **上游**:`00-overview.md` §11(成功标准)、所有 00-12 的设计文档
- **并行读**:GitHub Projects(具体 issue tracker)
- **下游**:每 Phase 结束写 `docs/retros/phase-N.md`(回顾),调整后续 Phase

---

## 28. 结语

这套 13 个 Phase 不是"一条直线",而是 **"关闭架构风险再加功能"** 的循环。Phase 0 / Phase 1 奠基,每个 Phase 开始前验证前序不变量;每个 Phase 结束前所有 invariant 测试必须绿。

**1.0 范围的底线**:单平台 native pipeline + 单一 task source-of-truth + 最小 provider/tool 集 + 真实可用的 TUI + 可靠的权限管道。

**1.0 不覆盖**:远程 session、LSP、Notebook、voice mode、DAG 流水线、typestate pipeline——这些在 1.1-1.3 路线图。

**风险管理**:每 Phase 的 Done 标准含 invariant 测试,里程碑按"关闭某个架构风险"衡量。审查 §14.4 点名的 4 个雷(phase 双权威、MCP framing、Delegated 权限洞、task.json 双写、worktree 磁盘爆炸)已经分别落到 Phase 1、3、4、7、9 的具体任务和 Done 标准里。

**时间管理**:基础 36 周 + 25% buffer = 典型 44-45 周(约 10-10.5 个月),两人团队。如果追加第三人,可压到 32 周(6 个月)。每 Phase 结束 go/no-go 决策点允许 buffer 动态分配。

---

**设计文档就到这里。代码见。**
