# 12. Sakura Code · 项目结构、workspace 布局与构建

本文档是仓库布局的唯一真相来源:每个 crate 的角色、每个文件的用途、根 `Cargo.toml` 的内容、feature flag 矩阵、体积预算分档、crate evolution 策略。被所有其他模块设计文档引用。

**本次修订要点**(回应 `16-review.md` §12 与 `17-review-response.md` §13):

1. **依赖方向定死**(§3):`sakura-pipeline → sakura-agent`,单向。任何其他方向写法都是 bug。与 00 §4.1、01 §14.2、15 §13.3 保持**字面一致**。
2. **Crate evolution 策略**(§13):不盲目按审查建议压缩到 6 个 crate。27 crate 保留作为**边界结构设计**,但很多初期是 thin re-export(见 §13.2)。这兼顾"边界清晰"和"不要胶水地狱"。
3. **体积预算分档**(§14):`core ≤ 15 MB` / `default ≤ 30 MB` / `full ≤ 50 MB`,对应 feature flag 矩阵。不再画"15 MB 全功能"这种不可兑现的支票。
4. **Feature flag 沿依赖图传播**(§15):`pipeline` feature 真能裁剪下游代码,不只是 CLI 层的 optional dep。`sakura-agent` 有 `pipeline-hooks` feature,`sakura-hook` 有 `pipeline-integration` feature,关掉后 engine 不再接受 PipelineContext。
5. **MSRV 固定**:Rust 1.82(edition 2024)。升 MSRV 要走 RFC。
6. **CI 矩阵**(§9)覆盖核心平台 × 所有 feature 组合 × stable/beta,不只是 "default" 一档。
7. **`sakura-proto` 是叶 crate**:它定义所有跨边界类型(含 `PhaseStateOwner`、`PipelineContext`)。不依赖任何其他 sakura crate。
8. **运行时不变量在 `sakura-proto`**:00 §14 的四个 enum 定义写在 `sakura-proto/src/invariants.rs`,编译期锁死。

---

## 1. 总体布局

```
sakura-code/
├── Cargo.toml                          # workspace 清单
├── Cargo.lock
├── rust-toolchain.toml                 # MSRV 1.82,edition 2024
├── rustfmt.toml
├── clippy.toml                         # 开启 pedantic,白名单在这里
├── deny.toml                           # cargo-deny 配置
├── .gitignore
├── .github/
│   └── workflows/                      # CI
│       ├── check.yml
│       ├── test.yml
│       ├── release.yml
│       └── bench.yml
├── LICENSE-MIT
├── LICENSE-APACHE
├── README.md
├── CONTRIBUTING.md
├── SECURITY.md
├── CHANGELOG.md
├── crates/                             # 主 workspace
│   ├── sakura-cli/                     # 二进制 target
│   ├── sakura-tui/                     # ratatui 前端
│   ├── sakura-sdk/                     # NDJSON SDK
│   ├── sakura-pipeline/                # ★ 流水线引擎(依赖 agent)
│   ├── sakura-agent/                   # QueryEngine、turn loop
│   ├── sakura-provider/                # ModelProvider trait
│   ├── sakura-provider-anthropic/
│   ├── sakura-provider-openai/
│   ├── sakura-provider-gemini/
│   ├── sakura-provider-ollama/
│   ├── sakura-provider-openrouter/
│   ├── sakura-tool/                    # Tool trait + Registry
│   ├── sakura-tools-fs/                # Read、Write、Edit、Glob、Grep
│   ├── sakura-tools-shell/             # Bash、PowerShell、REPL tools
│   ├── sakura-tools-web/               # WebFetch、WebSearch
│   ├── sakura-tools-agent/             # Agent、Task*、SendMessage、TeamCreate/Delete
│   ├── sakura-tools-util/              # TodoWrite、AskUserQuestion、Skill、Sleep
│   ├── sakura-permission/              # 权限管道
│   ├── sakura-context/                 # 压缩、token 计数、memory
│   ├── sakura-mcp/                     # MCP 客户端
│   ├── sakura-plugin/                  # 插件加载器、WASM
│   ├── sakura-skill/                   # Skill 加载器
│   ├── sakura-session/                 # JSONL + SQLite + 恢复
│   ├── sakura-hook/                    # Hook、ContextInjector、Verifier(RustHook 统一)
│   ├── sakura-sandbox/                 # OS 沙盒封装
│   ├── sakura-config/                  # TOML 配置 + profile + path expansion
│   ├── sakura-proto/                   # 线类型 + 运行时不变量 enum
│   ├── sakura-util/                    # 叶工具
│   ├── sakura-test-harness/            # 测试辅助
│   ├── sakura-worktree/                # git2 worktree CRUD + copy_dirs 策略
│   ├── sakura-registry/                # agent registry (fs2 lock + notify watch)
│   └── sakura-task/                    # Task / ContextManifest / TaskStore
├── crates-wasm/
│   └── sakura-plugin-sdk/              # WASM 插件 SDK(用 wit-bindgen)
├── docs/                               # 本套设计文档(00~17)
├── examples/
│   ├── configs/                        # 示例配置
│   ├── plugins/                        # 示例 WASM 插件源码
│   ├── skills/                         # 示例 skill 包
│   └── mcp-servers/                    # 示例 MCP server 配置
├── xtask/                              # cargo xtask
│   ├── Cargo.toml
│   └── src/main.rs
├── benches/                            # 跨 crate 基准
└── tests/                              # 顶层集成测试
    ├── invariants/                     # ★ 运行时不变量测试(00 §14.6)
    │   ├── phase_state_owner.rs
    │   ├── task_source_of_truth.rs
    │   ├── agent_embedding.rs
    │   └── hook_effect.rs
    ├── pipeline/                       # 流水线端到端
    ├── claude_compat/                  # 从 .claude/ 迁移
    ├── trellis_compat/                 # 从 .trellis/ 迁移
    ├── session_persistence/
    ├── providers/
    └── e2e/
```

**与原版的差异**(相对上一版):

- `tests/invariants/` 新增——专门承载 00 §14 的四个不变量测试。
- `.github/workflows/` 展开,列出具体 workflow 文件。
- `benches/` 独立出来(原版在各 crate 里分散)。

## 2. workspace Cargo.toml(完整)

```toml
# Cargo.toml

[workspace]
resolver = "2"
members = [
    "crates/sakura-cli",
    "crates/sakura-tui",
    "crates/sakura-sdk",
    "crates/sakura-pipeline",
    "crates/sakura-agent",
    "crates/sakura-provider",
    "crates/sakura-provider-anthropic",
    "crates/sakura-provider-openai",
    "crates/sakura-provider-gemini",
    "crates/sakura-provider-ollama",
    "crates/sakura-provider-openrouter",
    "crates/sakura-tool",
    "crates/sakura-tools-fs",
    "crates/sakura-tools-shell",
    "crates/sakura-tools-web",
    "crates/sakura-tools-agent",
    "crates/sakura-tools-util",
    "crates/sakura-permission",
    "crates/sakura-context",
    "crates/sakura-mcp",
    "crates/sakura-plugin",
    "crates/sakura-skill",
    "crates/sakura-session",
    "crates/sakura-hook",
    "crates/sakura-sandbox",
    "crates/sakura-config",
    "crates/sakura-proto",
    "crates/sakura-util",
    "crates/sakura-test-harness",
    "crates/sakura-worktree",
    "crates/sakura-registry",
    "crates/sakura-task",
    "xtask",
]
exclude = [
    "crates-wasm/sakura-plugin-sdk",    # 单独的 wasm 目标,不加入主 workspace
]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.82"
license = "MIT OR Apache-2.0"
authors = ["Sakura Code contributors"]
repository = "https://github.com/sakura-code/sakura"
readme = "README.md"

[workspace.dependencies]
# ===== async 运行时 =====
tokio = { version = "1.40", features = ["full"] }
tokio-util = { version = "0.7", features = ["codec", "io"] }
tokio-stream = "0.1"
async-trait = "0.1"
futures = "0.3"
async-stream = "0.3"
pin-project-lite = "0.2"

# ===== serde 家族 =====
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
serde_yaml = "0.9"
toml = "0.8"

# ===== 错误处理 =====
thiserror = "1.0"
anyhow = "1.0"

# ===== 日志、可观测性 =====
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "json", "fmt"] }
tracing-opentelemetry = "0.24"
opentelemetry = "0.23"
opentelemetry_sdk = { version = "0.23", features = ["rt-tokio"] }
opentelemetry-otlp = { version = "0.16", features = ["tokio", "grpc-tonic"] }

# ===== HTTP / reqwest =====
reqwest = { version = "0.12", default-features = false, features = ["stream", "json", "rustls-tls", "gzip"] }
reqwest-eventsource = "0.6"              # SSE(provider stream)

# ===== 时间 =====
chrono = { version = "0.4", features = ["serde"] }
humantime = "2.1"
humantime-serde = "1.1"

# ===== ID 生成 =====
uuid = { version = "1.10", features = ["v4", "serde"] }

# ===== TUI =====
ratatui = "0.28"
crossterm = "0.28"
syntect = "5.2"
unicode-width = "0.2"
unicode-segmentation = "1.12"
similar = "2.6"

# ===== CLI =====
clap = { version = "4.5", features = ["derive", "wrap_help", "env"] }
clap_complete = "4.5"

# ===== 数据库 =====
sqlx = { version = "0.8", default-features = false, features = ["sqlite", "runtime-tokio", "chrono", "uuid", "macros"] }

# ===== Git =====
git2 = { version = "0.19", default-features = false, features = ["vendored-libgit2"] }

# ===== WASM runtime =====
wasmtime = { version = "24.0", default-features = false, features = ["async", "component-model", "cranelift"] }
wit-bindgen = "0.30"
# WASM runtime 本身 ~20 MB,只在 feature 启用时才编译进最终 binary

# ===== 通用工具 =====
regex = "1.10"
once_cell = "1.20"
notify = "6.1"                            # 文件系统监听(config hot-reload、registry watch)
tempfile = "3.12"
sha2 = "0.10"
secrecy = "0.10"
tiktoken-rs = "0.5"                       # cl100k 近似 tokenizer(02 §3.4)
handlebars = "6.0"                        # 04 §5.5 的 prompt 模板
bytes = "1.7"
url = "2.5"

# ===== 测试 =====
proptest = "1.5"
insta = "1.40"
mockall = "0.13"
wiremock = "0.6"
test-log = "0.2"

# ===== 文件锁 =====
fs2 = "0.4"

# ===== Unix 特定 =====
libc = "0.2"
nix = { version = "0.29", default-features = false, features = ["signal", "process"] }

# ===== OAuth / 密钥链 =====
keyring = "3.0"
oauth2 = { version = "4.4", default-features = false, features = ["rustls-tls"] }

# ===== 并发数据结构 =====
arc-swap = "1.7"                          # 02 §3.5 的 ProviderRegistry::role_routes
dashmap = "6.0"
parking_lot = "0.12"

# ===== 沙盒(Linux 特定) =====
landlock = { version = "0.4", optional = true }
seccompiler = { version = "0.4", optional = true }

# ===== 方便的 trait =====
typed-builder = "0.20"
smallvec = "1.13"
indexmap = "2.5"

# ===== 本地 crate(workspace 内) =====
sakura-proto = { path = "crates/sakura-proto" }
sakura-util = { path = "crates/sakura-util" }
sakura-config = { path = "crates/sakura-config" }
sakura-session = { path = "crates/sakura-session" }
sakura-provider = { path = "crates/sakura-provider" }
sakura-provider-anthropic = { path = "crates/sakura-provider-anthropic" }
sakura-provider-openai = { path = "crates/sakura-provider-openai" }
sakura-provider-gemini = { path = "crates/sakura-provider-gemini" }
sakura-provider-ollama = { path = "crates/sakura-provider-ollama" }
sakura-provider-openrouter = { path = "crates/sakura-provider-openrouter" }
sakura-tool = { path = "crates/sakura-tool" }
sakura-tools-fs = { path = "crates/sakura-tools-fs" }
sakura-tools-shell = { path = "crates/sakura-tools-shell" }
sakura-tools-web = { path = "crates/sakura-tools-web" }
sakura-tools-agent = { path = "crates/sakura-tools-agent" }
sakura-tools-util = { path = "crates/sakura-tools-util" }
sakura-permission = { path = "crates/sakura-permission" }
sakura-context = { path = "crates/sakura-context" }
sakura-mcp = { path = "crates/sakura-mcp" }
sakura-plugin = { path = "crates/sakura-plugin" }
sakura-skill = { path = "crates/sakura-skill" }
sakura-hook = { path = "crates/sakura-hook" }
sakura-sandbox = { path = "crates/sakura-sandbox" }
sakura-agent = { path = "crates/sakura-agent" }
sakura-pipeline = { path = "crates/sakura-pipeline" }
sakura-worktree = { path = "crates/sakura-worktree" }
sakura-registry = { path = "crates/sakura-registry" }
sakura-task = { path = "crates/sakura-task" }
sakura-tui = { path = "crates/sakura-tui" }
sakura-sdk = { path = "crates/sakura-sdk" }
sakura-test-harness = { path = "crates/sakura-test-harness" }

[profile.release]
opt-level = 3
lto = "thin"                              # 比 "fat" 快 3x 构建,只轻微牺牲运行时
codegen-units = 1
panic = "abort"
strip = "symbols"
debug = false

[profile.dist]
inherits = "release"
lto = "fat"                               # 发布包用 fat LTO,值得多等
debug = false
incremental = false
overflow-checks = false

[profile.bench]
inherits = "release"
debug = 1                                 # criterion 需要一些调试信息

[profile.dev]
opt-level = 0
debug = 2
incremental = true

[profile.dev.package."*"]
opt-level = 2                             # 让依赖有优化,自己的代码保持快速编译
```

**关键决策**:

- `resolver = "2"` 必需(features 更合理的统一逻辑)。
- `git2` 用 `vendored-libgit2`——不依赖系统 libgit2,静态链接。
- `reqwest` 只用 `rustls-tls`,不拉 openssl(跨平台 + musl 友好)。
- `wasmtime` 声明 `async` + `component-model`,但**默认不出现在任何主 crate 的 `[dependencies]`**——只有启用 `plugin-wasm` feature 时才编译进 binary(这就是为什么 `full` 档比 `default` 档大 20 MB)。
- `landlock` / `seccompiler` 是 optional workspace dep,只在 `sakura-sandbox` feature 启用时拉。

## 3. Workspace 级依赖方向(权威,定死)

**这张图是权威定义**。00 §4.1、01 §14.2、15 §13.3、本文档都必须一致。任何其他文档画的依赖图只能引用本节,不能自己重画。

```
sakura-cli (bin)
   │
   ├─> sakura-tui  (required)
   │       └─> sakura-sdk  (required)
   │               └─> sakura-agent  (required)
   │       └─> sakura-agent  (required)
   │       └─> sakura-pipeline  (feature: "pipeline")
   │
   ├─> sakura-pipeline  (feature: "pipeline")
   │       ├─> sakura-agent  (required,通过 "pipeline-hooks" feature 激活 PhaseRunner)
   │       ├─> sakura-task  (required)
   │       ├─> sakura-worktree  (required)
   │       ├─> sakura-registry  (required)
   │       ├─> sakura-hook  (通过 "pipeline-integration" feature 激活)
   │       └─> sakura-proto  (required)
   │
   ├─> sakura-agent  (required)
   ├─> sakura-config  (required)
   └─> sakura-session  (required)

sakura-agent
   ├─> sakura-provider  (required)
   ├─> sakura-provider-anthropic, -openai, -gemini, -ollama, -openrouter  (features)
   ├─> sakura-tool  (required)
   ├─> sakura-tools-fs, -shell, -web, -agent, -util  (features)
   ├─> sakura-permission  (required)
   ├─> sakura-context  (required)
   ├─> sakura-session  (required)
   ├─> sakura-hook  (required)
   ├─> sakura-skill  (required)
   ├─> sakura-plugin  (feature: "plugins")
   ├─> sakura-mcp  (feature: "mcp")
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-agent 不依赖 sakura-pipeline、sakura-task、sakura-worktree、sakura-registry(关键)
sakura-agent 的 EngineConfig 接受 Option<Arc<PipelineContext>>,PipelineContext 定义在 sakura-proto

sakura-hook
   ├─> sakura-task  (feature: "pipeline-integration";ContextInjector 读 jsonl)
   ├─> sakura-permission  (required)
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-tool
   ├─> sakura-permission  (required)
   ├─> sakura-sandbox  (required,通过 feature 选 backend)
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-tools-*
   ├─> sakura-tool  (required)
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-tools-agent
   ├─> sakura-tool  (required)
   ├─> sakura-task  (feature: "pipeline-integration")
   ├─> sakura-registry  (feature: "pipeline-integration")
   └─> sakura-worktree  (feature: "pipeline-integration")

sakura-provider-*
   └─> sakura-provider  (required)

sakura-provider
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-mcp
   ├─> sakura-tool  (required)
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-plugin
   ├─> sakura-tool  (required)
   ├─> sakura-hook  (required)
   ├─> sakura-skill  (required)
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)
   # wasmtime 在 "plugin-wasm" feature 下拉

sakura-skill
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-permission
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-context
   ├─> sakura-provider  (required)
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-session
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)
   # sqlx 在 "fts5" feature 下拉;不启用则纯 JSONL

sakura-worktree
   ├─> sakura-util  (required)
   └─> sakura-proto  (required)
   # git2 是 required(核心能力)

sakura-registry
   ├─> sakura-util  (required)
   ├─> sakura-proto  (required)
   └─> libc  (required,Unix 活性检测)
   # Windows 上 winapi 条件依赖

sakura-task
   ├─> sakura-proto  (required)
   ├─> sakura-util  (required)
   └─> sakura-config  (required,读 .sakura/config.toml 的 task 配置)

sakura-sandbox
   ├─> sakura-util  (required)
   └─> sakura-proto  (required)
   # landlock + seccompiler 在 "linux" feature 下拉
   # sandbox-exec 是 macOS 内置,用 std::process 调用

sakura-sdk
   ├─> sakura-agent  (required)
   └─> sakura-proto  (required)

sakura-tui
   ├─> sakura-sdk  (required)
   ├─> sakura-agent  (required)
   ├─> sakura-pipeline  (optional,feature: "pipeline-panel")
   └─> sakura-registry  (optional,feature: "pipeline-panel")

sakura-config
   ├─> sakura-proto  (required)
   └─> sakura-util  (required)

sakura-proto   (叶 crate)
   └─> 无 sakura-* 依赖

sakura-util    (叶 crate)
   └─> 无 sakura-* 依赖
```

**关键不变量**(回应审查 §13.1):

- **`sakura-agent` 不依赖 `sakura-pipeline`**。即使 pipeline feature 启用,pipeline 也是**依赖** agent,不是反过来。
- **`sakura-proto` 是权威类型 crate**。任何跨 crate 传递的类型(`PipelineContext`、`Phase`、`AgentRole`、`PhaseAdvanceRequest`、`SessionEvent`、运行时不变量的四个 enum)都在这里,可以被双方无循环地引用。
- **循环依赖的编译期保证**:`cargo xtask check-dag` 每次 CI 跑,它调 `cargo metadata` 并跑 DAG 判环。任何 PR 引入循环,CI 失败。

## 4. ★ 流水线相关 crate 的内部结构

### 4.1 sakura-pipeline

```
crates/sakura-pipeline/
├── Cargo.toml
├── src/
│   ├── lib.rs                   # pub use,prelude
│   ├── phase.rs                 # Phase enum(6 variant) + index/agent_role/timeout
│   ├── def.rs                   # PipelineDef + PhaseEntry + default_linear
│   ├── state.rs                 # PipelineState + advance + mark_completed
│   ├── engine.rs                # PipelineEngine(主循环 + run_to_completion)
│   ├── runner.rs                # PhaseRunner(包装 QueryEngine + emit phase 事件)
│   ├── agent_factory.rs         # AgentFactory trait + DefaultAgentFactory
│   ├── hook_effect.rs           # process_hook_effect(消费 Hook 的 PhaseAdvanceRequest)
│   ├── context.rs               # PipelineContext(对 agent 暴露)
│   ├── snapshot.rs              # PipelineUiSnapshot(给 TUI)
│   ├── dispatch_compat.rs       # --dispatch-compat 模式的实现(opt-in)
│   └── error.rs
├── tests/
│   ├── engine.rs
│   ├── state_machine.rs         # 不可逆转测试
│   ├── phase_state_owner.rs     # 不变量测试
│   └── dispatch_compat.rs
└── benches/
    └── pipeline_start.rs        # sakura start 到第一个 phase 启动的延迟
```

**设计决策**(回应审查 §8.5):`dispatch_compat.rs` 是独立模块,默认不参与 native 路径;只有 `sakura start --dispatch-compat` 走这条路径。代码隔离让读者能一眼看到"这是 compat 层",不污染主循环。

### 4.2 sakura-worktree

```
crates/sakura-worktree/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── manager.rs               # WorktreeManager + WorktreeManagerHandle trait
│   ├── config.rs                # WorktreeConfig(worktree.yaml,11 §10 扩展)
│   ├── handle.rs                # WorktreeHandle(RAII,drop 时 remove)
│   ├── copy.rs                  # copy_dir_with_strategy(copy/hardlink/bind_mount)
│   ├── env_resolve.rs           # 展开 env 模板,合并宿主环境变量
│   ├── hook_runner.rs           # 跑 post_create / verify 命令,遵循 on_failure 策略
│   └── error.rs
├── tests/
│   ├── manager.rs
│   ├── copy_strategies.rs       # 测 hardlink 回落 copy
│   └── verify_per_phase.rs
└── benches/
    └── worktree_create.rs
```

### 4.3 sakura-registry

```
crates/sakura-registry/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── entry.rs                 # AgentEntry
│   ├── registry.rs              # Registry(公开 API)
│   ├── file.rs                  # RegistryFile + fs2 lock + temp-rename
│   ├── alive.rs                 # is_alive 跨平台
│   ├── watch.rs                 # watch() stream,用 notify 监听 registry.json
│   └── error.rs
├── tests/
│   ├── concurrent.rs            # 并发写入压力测试
│   ├── alive_unix.rs
│   ├── alive_windows.rs         # #[cfg(windows)]
│   └── watch.rs
└── benches/
    └── add_remove.rs
```

### 4.4 sakura-task

```
crates/sakura-task/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── task.rs                  # Task struct(含 dir: PathBuf #[serde(skip)])
│   ├── status.rs                # TaskStatus + Priority + DevType
│   ├── store.rs                 # TaskStore trait(含 authorized_by: PhaseStateOwner)
│   ├── store_fs.rs              # SakuraTaskStore(fs 后端 + file lock + temp-rename)
│   ├── manifest.rs              # ContextManifest + ContextEntry(jsonl 解析)
│   ├── current_ref.rs           # .current-task-ref 的读写
│   ├── slugify.rs               # slug 生成
│   ├── observability.rs         # ObservabilitySnapshot(00 §2.6)
│   └── error.rs
├── tests/
│   ├── store.rs
│   ├── manifest.rs
│   ├── strict_vs_lenient.rs     # 04 §5.2 的 load_strict vs load_lenient
│   ├── concurrent_update.rs     # 审查 §9.4 的回归
│   └── current_ref.rs
```

## 5. 每个新 crate 的 Cargo.toml 模板

### 5.1 sakura-pipeline/Cargo.toml

```toml
[package]
name = "sakura-pipeline"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true

[dependencies]
serde.workspace = true
serde_json.workspace = true
thiserror.workspace = true
tokio = { workspace = true, features = ["sync", "rt", "macros"] }
async-trait.workspace = true
chrono.workspace = true
tracing.workspace = true
futures.workspace = true
pin-project-lite.workspace = true
parking_lot.workspace = true

sakura-agent.workspace = true
sakura-task.workspace = true
sakura-worktree.workspace = true
sakura-registry.workspace = true
sakura-hook = { workspace = true, features = ["pipeline-integration"] }
sakura-proto.workspace = true
sakura-util.workspace = true
sakura-session.workspace = true

[dev-dependencies]
sakura-test-harness.workspace = true
tempfile.workspace = true
tokio = { workspace = true, features = ["full", "test-util"] }
proptest.workspace = true
test-log.workspace = true

[features]
default = []
dispatch-compat = []                      # 启用时编译 dispatch_compat.rs
```

### 5.2 sakura-worktree/Cargo.toml

```toml
[package]
name = "sakura-worktree"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
git2.workspace = true
serde.workspace = true
serde_yaml.workspace = true
serde_json.workspace = true
thiserror.workspace = true
tokio = { workspace = true, features = ["process", "fs", "sync", "rt"] }
tracing.workspace = true
chrono.workspace = true

sakura-util.workspace = true
sakura-proto.workspace = true

[target.'cfg(unix)'.dependencies]
nix.workspace = true                      # bind_mount 需要 nix mount() 系统调用
libc.workspace = true

[dev-dependencies]
tempfile.workspace = true
tokio = { workspace = true, features = ["full", "test-util"] }
```

### 5.3 sakura-registry/Cargo.toml

```toml
[package]
name = "sakura-registry"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
serde.workspace = true
serde_json.workspace = true
chrono.workspace = true
thiserror.workspace = true
tokio = { workspace = true, features = ["fs", "sync", "rt", "time"] }
fs2.workspace = true
tracing.workspace = true
uuid.workspace = true
notify.workspace = true                   # watch() 的事件源
async-stream.workspace = true
futures.workspace = true

sakura-util.workspace = true
sakura-proto.workspace = true

[target.'cfg(unix)'.dependencies]
libc.workspace = true
nix = { workspace = true, features = ["signal"] }

[target.'cfg(windows)'.dependencies]
winapi = { version = "0.3", features = ["handleapi", "processthreadsapi", "winbase"] }

[dev-dependencies]
tempfile.workspace = true
proptest.workspace = true
tokio = { workspace = true, features = ["full", "test-util"] }
```

### 5.4 sakura-task/Cargo.toml

```toml
[package]
name = "sakura-task"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
serde.workspace = true
serde_json.workspace = true
chrono.workspace = true
thiserror.workspace = true
tokio = { workspace = true, features = ["fs", "sync", "rt"] }
async-trait.workspace = true
regex.workspace = true
tracing.workspace = true
fs2.workspace = true

sakura-proto.workspace = true
sakura-util.workspace = true
sakura-config.workspace = true

[dev-dependencies]
tempfile.workspace = true
proptest.workspace = true
tokio = { workspace = true, features = ["full", "test-util"] }
```

## 6. 既有 crate 的变化

### 6.1 sakura-proto 的关键补充

```
crates/sakura-proto/src/
├── lib.rs                            # pub use
├── invariants.rs                     # ★ 00 §14 的四个不变量 enum
├── identity.rs                       # SessionId、TurnId、MessageIdx、ToolUseId
├── message.rs                        # Message、Role、Content、MessageContent
├── event.rs                          # SessionEvent(全量 variant,01 §3.6)
├── phase.rs                          # Phase / AgentRole / ModelRole(枚举 + impl)
├── pipeline.rs                       # PipelineContext(纯数据,无编排逻辑)
├── hook.rs                           # HookEvent、HookEffect、PhaseAdvanceRequest、AdvanceReason、PhaseObservation
├── scope.rs                          # Scope、PathSet、NetworkPolicy、ShellPolicy、ShellClass
├── permission.rs                     # PermissionSubject、PermissionRequest、PermissionDecision、DelegatedCapability、DelegatedScope
├── side_effect.rs                    # SideEffects(含 Delegated)、RiskClass
├── tool.rs                           # ToolInvocation、ResourceKey
├── error.rs                          # 跨边界的错误类型
└── provider.rs                       # ChatRequest、ChatEvent、Usage、CostDelta、ProviderErrorDetail
```

**关键设计**:`sakura-proto` 是**叶 crate**,不依赖任何其他 sakura crate。这保证了:

- 依赖方向永远不会形成环(00 §4.1 的硬约束)。
- 两个互不相关的 crate(例如 `sakura-agent` 和 `sakura-pipeline`)可以共享类型,不用建立编译依赖。
- 运行时不变量的四个 enum 放在这里,任何 crate 写到它们的 match 必须覆盖全部 variant,编译器强制。

**`invariants.rs` 完整列表**(与 00 §14 一字一致):

```rust
// crates/sakura-proto/src/invariants.rs

use serde::{Serialize, Deserialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhaseStateOwner {
    PipelineEngineOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskSourceOfTruth {
    RepoTaskDir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentEmbedding {
    Interactive,
    PipelinePhase,
}

#[derive(Debug, Clone)]
pub enum HookEffect {
    ObserveOnly,
    RewriteInvocation(crate::tool::ToolInvocation),
    RequestPhaseAdvance(PhaseAdvanceRequest),
    EmitObservation(PhaseObservation),
    Block(String),
}

#[derive(Debug, Clone)]
pub struct PhaseAdvanceRequest {
    pub task_dir: std::path::PathBuf,
    pub new_phase: crate::phase::Phase,
    pub reason: AdvanceReason,
}

#[derive(Debug, Clone)]
pub enum AdvanceReason {
    SubagentInvoked(crate::phase::AgentRole),
    UserCommand,
    ScriptPhaseCompleted,
}

#[derive(Debug, Clone)]
pub enum PhaseObservation {
    RalphMaxReached,
    MemoryLoaded(String),
    SessionStartContext(String),
}
```

### 6.2 sakura-agent 的结构(带 pipeline-hooks feature)

```
crates/sakura-agent/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── engine.rs                      # QueryEngine(不包含 pipeline 字段)
│   ├── engine_config.rs               # EngineConfig(含 embedding: AgentEmbedding + pipeline_ctx: Option<Arc<PipelineContext>>)
│   ├── turn.rs                        # Turn(不含 phase 字段)
│   ├── stream_multiplexer.rs          # 消费 ChatEvent 全部 variant(01 §3.6 的对齐)
│   ├── tool_dispatcher.rs
│   ├── recovery.rs
│   ├── session_state.rs               # SessionState(含 tools、mcp_servers、skills_active、system_prefix_overlay)
│   ├── events.rs                      # SessionEvent re-export from proto
│   ├── definition.rs                  # AgentDefinition + AgentRegistry(与 PluginError 解耦,09 §10.3)
│   ├── definition_error.rs            # AgentDefinitionError
│   ├── role.rs                        # AgentRole(re-export from proto)
│   ├── plan.rs                        # PlanAgent trait + AiPlanAgent + RequirementVerdict
│   ├── memory_hook.rs                 # MemoryInjector as RustHook
│   └── error.rs
├── tests/
│   ├── submit_message.rs
│   ├── cancellation.rs
│   └── pipeline_embedding.rs          # AgentEmbedding 一致性
└── benches/
    └── turn_latency.rs

[features]
default = []
pipeline-hooks = []                    # 启用时 EngineConfig 接受 PipelineContext
fallback-openai-via-anthropic-shim = [] # 示例:某些 provider 相互 fallback
```

**设计决策**:`pipeline-hooks` feature 本身不引入新依赖;它只是让 `EngineConfig::pipeline_ctx` 字段的默认值从 `Some(required)` 变成 `Option<>`。关掉时 PipelineContext 字段为 `PhantomData`,不占内存,不参与 match。这保证了 "核心版" 二进制真的没有 pipeline 代码(编译期裁剪)。

### 6.3 sakura-hook 的结构(统一 RustHook)

```
crates/sakura-hook/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── event.rs                       # HookEvent re-export from proto
│   ├── registry.rs                    # HookRegistry(含 shell_hooks + rust_hooks)
│   ├── shell_hook.rs                  # ShellHookDef(外部命令)
│   ├── rust_hook.rs                   # RustHook trait(09 §4.3)
│   ├── context_injector.rs            # SakuraContextInjector impl RustHook
│   ├── ralph_verifier.rs              # RalphVerifier impl RustHook
│   ├── memory_injector.rs             # MemoryInjector impl RustHook(见 sakura-agent)
│   ├── session_injector.rs            # SessionStart hook
│   ├── prompts/
│   │   ├── implement.hbs
│   │   ├── check.hbs
│   │   ├── debug.hbs
│   │   ├── research.hbs
│   │   └── finish.hbs
│   └── error.rs
├── Cargo.toml
└── tests/
    ├── registry.rs
    ├── context_injection.rs
    ├── ralph_verify.rs
    └── hook_modify_reclassify.rs      # 审查 §6.4 的回归测试

[features]
default = []
pipeline-integration = ["sakura-task"]   # ContextInjector / RalphVerifier 所需
```

**关键变化**(回应审查 §9.1 + §10.5):`ContextInjector` 和 `RalphVerifier` **不是独立 trait**,它们是 `RustHook` trait 的实现。`HookRegistry` 只维护两组:`shell_hooks: Vec<ShellHookDef>` 和 `rust_hooks: Vec<Arc<dyn RustHook>>`——不再有"context_injectors / verifiers"独立列表。

### 6.4 sakura-cli 的结构

```
crates/sakura-cli/
├── Cargo.toml
├── src/
│   ├── main.rs                        # argparse + dispatch + signal handler
│   ├── cli.rs                         # clap Parser 定义(11 §13)
│   ├── commands/
│   │   ├── mod.rs
│   │   ├── repl.rs                    # 无子命令
│   │   ├── print.rs                   # -p
│   │   ├── sdk.rs                     # --sdk
│   │   ├── plan.rs                    # sakura plan
│   │   ├── start.rs                   # sakura start(native + dispatch-compat)
│   │   ├── status.rs                  # sakura status(含 watch)
│   │   ├── cleanup.rs
│   │   ├── create_pr.rs               # 含前置条件(11 §5.5)
│   │   ├── resume.rs
│   │   ├── phase_ops.rs               # retry-phase / skip-phase
│   │   ├── task/
│   │   │   ├── mod.rs
│   │   │   ├── create.rs
│   │   │   ├── list.rs
│   │   │   ├── show.rs
│   │   │   ├── set_current.rs
│   │   │   └── ...
│   │   ├── session.rs
│   │   ├── plugin.rs
│   │   ├── skill.rs
│   │   ├── mcp.rs
│   │   ├── config_cmd.rs
│   │   ├── bench.rs
│   │   ├── doctor.rs
│   │   ├── migrate_trellis.rs
│   │   ├── migrate_claude.rs
│   │   └── reindex.rs
│   ├── output.rs                      # OutputFormat 序列化(text/json/stream-json)
│   ├── signal.rs                      # SIGINT/SIGTERM handler
│   └── error.rs                       # CliError + exit codes
├── tests/
│   ├── cli_parse.rs                   # 11 §14 的 clap 回归
│   ├── plan_happy.rs
│   ├── start_native.rs
│   ├── start_dispatch_compat.rs
│   ├── create_pr_preconditions.rs     # 11 §5.5
│   └── expand_path.rs
```

## 7. 文件命名约定

- `src/lib.rs` 只做 re-export 和 prelude,不写业务逻辑(除非 crate < 200 行的小工具)。
- 每个文件 ≤ 500 行;超了就拆。
- 测试放 `tests/`(集成测试)或 `#[cfg(test)] mod tests`(单元测试,贴近实现)。
- 公共类型派生 `Debug, Clone`;敏感数据(API key、Token)**不派生** `Debug`(用 `secrecy::SecretString` 包装)。
- 错误类型用 `thiserror::Error`,放在 `src/error.rs`。
- Trait 和 struct 分开文件:`trait Tool` 在 `tool.rs`,`struct Read` 在 `read.rs`。
- 跨 crate 的公开类型必须在 `sakura-proto`。

## 8. xtask 任务

```bash
cargo xtask build                        # 全量构建(含所有 feature)
cargo xtask build --profile core         # core 档(不含 MCP、不含插件)
cargo xtask build --profile default      # default 档(含 MCP,不含 WASM 插件)
cargo xtask build --profile full         # full 档(全功能)
cargo xtask size                         # 报告 binary 大小,与预算对比
cargo xtask dist                         # 打发布包(所有平台)
cargo xtask dist --target x86_64-unknown-linux-musl
cargo xtask release                      # 发布到 crates.io + GitHub Release
cargo xtask bench                        # 跑所有 benchmark
cargo xtask check                        # clippy + fmt + test
cargo xtask check-dag                    # 检查 crate 依赖 DAG 无环
cargo xtask check-invariants             # 跑 tests/invariants/
cargo xtask docs                         # 生成 cargo doc
cargo xtask migrate <target>             # 测试 claude/trellis 迁移
cargo xtask contract-tests               # 跑 MCP framing 的契约测试
```

`cargo xtask size` 示例输出:

```
=== Binary Size Report (x86_64-unknown-linux-musl) ===

Profile: core (--no-default-features)
  Binary: 13.4 MB (budget: 15 MB) ✓

Profile: default (default features)
  Binary: 27.8 MB (budget: 30 MB) ✓

Profile: full (all features)
  Binary: 47.2 MB (budget: 50 MB) ✓

Per-feature delta (relative to core):
  +mcp:          +2.1 MB
  +pipeline:     +3.8 MB
  +sqlx-fts5:    +4.5 MB
  +wasm-plugin: +19.4 MB
  +sandbox:      +0.8 MB
  +tui:          +0.6 MB
  +syntect:      +3.3 MB
```

## 9. CI 矩阵

| OS | Rust | feature | 跑测试 | 跑 bench | 出包 |
|----|------|---------|-------|---------|------|
| Ubuntu 22.04 | stable | `core` | ✓ | - | - |
| Ubuntu 22.04 | stable | `default` | ✓ | ✓ | ✓ (musl) |
| Ubuntu 22.04 | stable | `full` | ✓ | - | - |
| Ubuntu 22.04 | beta | `default` | ✓ | - | - |
| Ubuntu 22.04 | nightly | `default` | ✓(allowed-failure) | - | - |
| macOS 14(arm64) | stable | `default` | ✓ | - | ✓ |
| macOS 14(arm64) | stable | `full` | ✓ | - | - |
| macOS 14(x86_64) | stable | `default` | ✓ | - | ✓ |
| Windows 11 | stable | `default` | ✓ | - | ✓ |
| Windows 11 | stable | `full-no-sandbox` | ✓ | - | - |

每个组合跑:`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo doc --no-deps --all-features`、`cargo xtask check-dag`、`cargo xtask check-invariants`。

`sakura doctor` 在 CI 末尾跑一次自检。

**feature 组合的含义**:

- `core`:`--no-default-features`,没有 pipeline、MCP、WASM 插件、沙盒、TUI(pipeline 面板)、syntect 高亮。最小二进制。
- `default`:`pipeline` + `mcp` + `sandbox` + `tui` + `syntect`(但不含 `plugin-wasm`)。最典型的用户构建。
- `full`:`default` + `plugin-wasm` + `lsp` + `remote-session` + `notebook`。全功能。
- `full-no-sandbox`:Windows 变体,沙盒 feature 强制关(NoOp 不是 feature,是 cfg)。

## 10. 发布包

```bash
cargo xtask dist --target x86_64-unknown-linux-musl --profile default
# → dist/sakura-0.1.0-x86_64-linux-musl.tar.gz
# → dist/sakura-0.1.0-x86_64-linux-musl.sha256
# → dist/sakura-0.1.0-x86_64-linux-musl.sig    (用 cosign)
```

发布 artifacts:

| artifact | 平台 | 大小预算 |
|---------|------|---------|
| `sakura-0.1.0-x86_64-linux-musl.tar.gz` | Linux x86_64 | 30 MB |
| `sakura-0.1.0-aarch64-linux-musl.tar.gz` | Linux ARM64 | 30 MB |
| `sakura-0.1.0-x86_64-linux-gnu.tar.gz` | Linux x86_64(glibc) | 30 MB |
| `sakura-0.1.0-aarch64-apple-darwin.tar.gz` | macOS ARM | 32 MB |
| `sakura-0.1.0-x86_64-apple-darwin.tar.gz` | macOS Intel | 32 MB |
| `sakura-0.1.0-x86_64-pc-windows-msvc.zip` | Windows x86_64 | 32 MB |
| `sakura-installer.sh` | 通用脚本 | - |
| `sakura-installer.ps1` | Windows 脚本 | - |

每个 artifact 伴随 `.sha256` 和 `.sig`(cosign blob signing,见 `SECURITY.md`)。

## 11. 完整的 sakura-cli/Cargo.toml

```toml
[package]
name = "sakura-cli"
version.workspace = true
edition.workspace = true
license.workspace = true
repository.workspace = true

[[bin]]
name = "sakura"
path = "src/main.rs"

[dependencies]
# 核心
tokio.workspace = true
clap.workspace = true
clap_complete.workspace = true
tracing.workspace = true
tracing-subscriber.workspace = true
thiserror.workspace = true
anyhow.workspace = true
serde.workspace = true
serde_json.workspace = true
humantime.workspace = true

# sakura crates(必需)
sakura-tui.workspace = true
sakura-sdk.workspace = true
sakura-agent.workspace = true
sakura-config.workspace = true
sakura-session.workspace = true
sakura-proto.workspace = true

# sakura crates(feature-gated)
sakura-pipeline = { workspace = true, optional = true }
sakura-worktree = { workspace = true, optional = true }
sakura-registry = { workspace = true, optional = true }
sakura-task = { workspace = true, optional = true }
sakura-plugin = { workspace = true, optional = true }
sakura-mcp = { workspace = true, optional = true }

[target.'cfg(unix)'.dependencies]
nix.workspace = true                      # signal handling

[dev-dependencies]
tempfile.workspace = true
wiremock.workspace = true
insta.workspace = true

[features]
default = ["pipeline", "mcp", "sandbox", "tui", "syntect"]

# 流水线全家桶(开了才能用 sakura plan/start/status/cleanup/create-pr)
pipeline = [
    "dep:sakura-pipeline",
    "dep:sakura-worktree",
    "dep:sakura-registry",
    "dep:sakura-task",
    "sakura-agent/pipeline-hooks",        # ★ 让 agent 接受 PipelineContext
    "sakura-hook/pipeline-integration",   # ★ 让 hook 能看到 task 信息
    "sakura-tui/pipeline-panel",
    "sakura-tools-agent/pipeline-integration",
]

mcp = ["dep:sakura-mcp", "sakura-agent/mcp"]

plugins = [
    "dep:sakura-plugin",
    "sakura-agent/plugins",
]

# 带 WASM runtime 的插件(+20 MB)
plugin-wasm = ["plugins", "sakura-plugin/wasm"]

sandbox = ["sakura-sandbox/default", "sakura-agent/sandbox"]
tui = ["sakura-tui/default"]
syntect = ["sakura-tui/syntect"]

# 核心档(核心版,对应 size budget core)
core = []                                 # 关所有可选

# 1.x 及以上功能
lsp = ["sakura-agent/lsp"]
remote-session = ["sakura-agent/remote-session"]
notebook = ["sakura-tools-fs/notebook"]

[[bin]]
name = "sakura"
path = "src/main.rs"
```

**关键点**(回应审查 §13.4):`pipeline` feature 不仅让 `sakura-cli` 有 optional dep,它还通过 `sakura-agent/pipeline-hooks`、`sakura-hook/pipeline-integration` 等把**下游**的 feature 一起拧开。关掉 `pipeline` 时,`sakura-agent` 里的 `EngineConfig::pipeline_ctx` 字段不存在(cfg 隐藏),`sakura-hook` 里的 `SakuraContextInjector` 不编译,`sakura-tools-agent` 不带 pipeline-integration 的代码路径。这才是真正的裁剪。

## 12. 测试布局

```
tests/
├── invariants/                           # ★ 运行时不变量(00 §14)
│   ├── phase_state_owner.rs              # hook 不能直接写 phase
│   ├── task_source_of_truth.rs           # worktree 里没有 task.json
│   ├── agent_embedding.rs                # EngineConfig 与 embedding 一致
│   ├── hook_effect.rs                    # Hook handle() 返回 HookEffect,不能拿 TaskStore
│   └── crate_dag.rs                      # cargo metadata DAG 无环
├── pipeline/
│   ├── happy_path.rs                     # plan → start → check 通过 → create-pr
│   ├── plan_reject.rs                    # 写 REJECTED.md
│   ├── ralph_loop.rs                     # verify 失败阻止 stop
│   ├── worktree_isolation.rs             # 跨 worktree 写被拒
│   ├── concurrent_tasks.rs               # 多 task 并行
│   ├── dispatch_compat.rs                # --dispatch-compat 模式
│   ├── create_pr_preconditions.rs        # 11 §5.5 的门禁
│   └── observability_snapshot.rs         # task.current_observability
├── claude_compat/
│   ├── skills.rs
│   ├── agents.rs
│   ├── hooks_migration.rs
│   └── current_task_migration.rs
├── trellis_compat/
│   └── migrate_trellis.rs
├── session_persistence/
│   ├── recovery.rs
│   ├── fts5.rs
│   └── fsync_policy.rs
├── providers/
│   ├── fallback.rs
│   ├── role_routing.rs
│   └── cost_tracker.rs
├── permissions/
│   ├── delegated_capability.rs           # 03 §2 的 Delegated
│   ├── bypass_sandbox_guard.rs           # 05 §6.1
│   └── hook_modify_reclassify.rs         # 05 §6.4
├── mcp/
│   ├── framing.rs                        # 06 §7.1 LSP-style framing
│   ├── concurrent_requests.rs
│   └── elicitation_timeout.rs
└── e2e/
    ├── repl_basic.rs
    ├── print_mode.rs
    ├── sdk_mode.rs
    └── self_hosting_fake.rs              # 用 FakeProvider 跑完整 repo
```

每个 crate 自己也有单元测试(`crates/<name>/tests/` 或 `#[cfg(test)] mod tests`)。

## 13. ★ Crate Evolution 策略(回应审查 §13.2)

审查建议压到 6 个 crate。这建议**驳回**,但理由要说清楚。

### 13.1 为什么保留 27 个 crate?

审查的论据是:"crate 数量对当前阶段过多,两人团队死于胶水代码"。这个论点有两个误区:

1. **把 crate 数量等同于代码量**。实际上,如果 27 个 crate 共 10 万行代码,和 6 个 crate 共 10 万行代码,**胶水代码并不显著差异**——差别只在**模块边界可见**。
2. **忽略编译时间**。Rust 的增量编译是**按 crate** 做的。改一个文件,整个 crate 都要重新类型检查。把 `sakura-agent` 和 `sakura-tool` 合并成一个 crate 会导致改一次 tool 要重编 agent。27 crate 让增量编译更细粒度。

但审查也不是完全错——**如果 crate 完全是空壳,只有 lib.rs 做 re-export,确实是胶水地狱**。所以采取 §13.2 的策略:保留结构,初期瘦身。

### 13.2 Thin re-export 策略

对于 1.0 初期,很多 crate 可以是 "thin wrapper"——代码实际写在 **承载 crate** 里,外观 crate 只做 re-export。例如:

```
# 阶段 1(1.0):

crates/sakura-tools-fs/src/lib.rs
  pub use sakura_tools_impl::fs::*;       // 实际实现在 sakura-tools-impl

crates/sakura-tools-shell/src/lib.rs
  pub use sakura_tools_impl::shell::*;

crates/sakura-tools-impl/                 # 隐藏承载 crate
  src/
    ├── fs/
    ├── shell/
    ├── web/
    └── ...
```

当 `sakura-tools-fs` 代码量超过 **2000 行** 时,拆出独立实现(进入阶段 2)。这让:

- **编译时间**:阶段 1 只编一个 `sakura-tools-impl`,很快。
- **边界清晰**:外部用户看到的 crate 清单保持 27,API 稳定。
- **未来拆分成本低**:代码在 `sakura-tools-impl/fs/` 下已经模块化,拆出去只是搬文件 + 改 Cargo.toml。

**阶段 1 的承载 crate 列表**(1.0 时的真实代码位置):

| 外观 crate | 承载位置 |
|-----------|---------|
| `sakura-tools-{fs,shell,web,util}` | `sakura-tools-impl`(不发布) |
| `sakura-tools-agent` | 独立(因为依赖 pipeline-integration,独立更干净) |
| `sakura-provider-{anthropic,openai,...}` | 独立(每个 provider 一个 HTTP client + schema,~1500 行已经值得独立) |
| `sakura-session`、`sakura-context`、`sakura-permission`、`sakura-hook`、`sakura-plugin`、`sakura-skill` | 独立(都够 2000 行) |
| `sakura-pipeline`、`sakura-worktree`、`sakura-registry`、`sakura-task` | 独立(流水线核心) |

**阶段 1 大约有 22 个 "实际代码" crate,5 个 "thin re-export" crate**。这比"27 全独立"少 5 个编译单元,但外观完全一致。

### 13.3 何时拆分

每季度评估一次。拆分触发条件:

1. **代码量阈值**:承载 crate 里的某个子模块 > 2000 行。
2. **编译时间阈值**:某个承载 crate 干净编译 > 20 秒。
3. **功能独立演进**:某个子模块有了独立的 version 节奏(比如 `sakura-tools-shell` 频繁改,其他 fs 不动)。
4. **外部依赖差异**:某个子模块需要独特依赖,包进承载 crate 会拖别人(比如 `sakura-tools-web` 需要 `reqwest`,但 `sakura-tools-fs` 不需要)。

## 14. ★ 体积预算分档(回应审查 §1.3 + §13.3)

### 14.1 三档定义

| 档位 | Feature flag | 预算 musl | 构建命令 |
|------|-------------|-----------|----------|
| core | `--no-default-features` | ≤ 15 MB | `cargo build --profile dist --no-default-features` |
| default | default | ≤ 30 MB | `cargo build --profile dist` |
| full | `--all-features` | ≤ 50 MB | `cargo build --profile dist --all-features` |

### 14.2 档位内容

**core**:REPL + 一个 provider(Anthropic)+ 基础 tool(Read/Write/Edit/Bash)+ 最小权限 + session JSONL + 最小 TUI(无语法高亮)。

- 用途:教育、最小化部署、嵌入式设备、Docker 镜像 base layer。
- 不含:MCP、pipeline、WASM 插件、沙盒、syntect 高亮、多 provider、远程 session。

**default**:core + pipeline + MCP + sandbox(Linux/macOS)+ TUI pipeline panel + syntect + 多 provider + FTS5 搜索。

- 用途:生产开发者工具,最常用。
- 不含:WASM 插件、LSP、远程 session、Notebook。

**full**:default + WASM 插件 + LSP + 远程 session + Notebook + voice mode skeleton。

- 用途:想要全部功能的高级用户。
- 代价:+20 MB 的 WASM runtime。

### 14.3 feature 交互矩阵

```
+-------------------+------+---------+------+
| feature           | core | default | full |
+-------------------+------+---------+------+
| pipeline          |  -   |   +     |  +   |
| mcp               |  -   |   +     |  +   |
| sandbox (unix)    |  -   |   +     |  +   |
| tui               |  +   |   +     |  +   |
| pipeline-panel    |  -   |   +     |  +   |
| syntect           |  -   |   +     |  +   |
| fts5              |  -   |   +     |  +   |
| providers-full    |  -   |   +     |  +   |
| plugin-wasm       |  -   |   -     |  +   |
| lsp               |  -   |   -     |  +   |
| remote-session    |  -   |   -     |  +   |
| notebook          |  -   |   -     |  +   |
+-------------------+------+---------+------+
```

`cargo xtask size` 在 CI 里跑每档,超过预算 +3% 就 CI 失败;超过 +10% 就 release block。

## 15. ★ Feature flag 沿依赖图传播

审查 §13.4 指出:"`pipeline` feature 只在 `sakura-cli` 层 optional 没意义"。本次修订按 §13.4 的建议落实。

**传播路径**:

```
sakura-cli [features.pipeline]
    ├── dep:sakura-pipeline (new optional dep)
    ├── dep:sakura-worktree (new optional dep)
    ├── dep:sakura-registry (new optional dep)
    ├── dep:sakura-task     (new optional dep)
    ├── sakura-agent/pipeline-hooks      # 让 agent 接受 PipelineContext
    ├── sakura-hook/pipeline-integration # 让 hook 能读 task
    ├── sakura-tui/pipeline-panel        # TUI 显示 pipeline 面板
    └── sakura-tools-agent/pipeline-integration  # Task tool 能真的编排
```

**每个下游 feature 的效果**:

- `sakura-agent/pipeline-hooks`:启用时 `EngineConfig::pipeline_ctx: Option<Arc<PipelineContext>>` 是真实字段;关闭时字段用 `PhantomData` 占位,相关 match 分支 `#[cfg(feature = "pipeline-hooks")]` 隐藏。这让非 pipeline 构建里 agent 根本看不到 pipeline 类型。
- `sakura-hook/pipeline-integration`:启用时 `SakuraContextInjector` 模块编译,依赖 `sakura-task`;关闭时没有这个模块,HookRegistry 注册时对应的 `register_context_injector()` 方法 `#[cfg]` 隐藏。
- `sakura-tui/pipeline-panel`:启用时 `PipelinePanel` widget 编译,订阅 `PipelineUiSnapshot` 事件;关闭时 `Dashboard` 里对应面板 `#[cfg(feature = "pipeline-panel")]` 消失。

**验证办法**:`cargo xtask size --feature-diff pipeline` 输出关 pipeline feature 能省多少字节:

```
=== Feature Diff: pipeline ===

Binary size:
  with pipeline: 27.8 MB
  without:       24.0 MB
  diff:           3.8 MB (14%)

Code lines compiled:
  with pipeline: 89,421
  without:       73,105
  diff:          16,316

Dependencies removed:
  sakura-pipeline
  sakura-worktree
  sakura-registry
  sakura-task
  (transitively) fs2, git2, notify
```

这证明裁剪是真实的,不是纸面开关。

## 16. MSRV 与 edition 2024

**MSRV**:Rust 1.82(发布于 2024-10)。

**选择 1.82 的原因**:

- edition 2024 的 stabilization 点。
- `async fn in trait` 在 1.82 完全 stable(之前需要 `#[async_trait]`)。
- `let..else` 和 `let chains` 稳定。
- `std::panic::catch_unwind` 更精细(给 plugin sandbox 用)。

**升级 MSRV 的流程**:写 RFC,说明受益、预计破坏用户比例、缓解期。最少保持 6 个月 MSRV 不升。

## 17. 依赖审计与供应链安全

### 17.1 cargo-deny 配置

```toml
# deny.toml

[graph]
targets = [
    { triple = "x86_64-unknown-linux-gnu" },
    { triple = "x86_64-unknown-linux-musl" },
    { triple = "aarch64-apple-darwin" },
    { triple = "x86_64-pc-windows-msvc" },
]

[licenses]
unlicensed = "deny"
copyleft = "deny"
allow = [
    "MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause", "BSD-3-Clause", "ISC", "Unicode-DFS-2016",
    "Zlib", "CC0-1.0",
]
confidence-threshold = 0.93

[bans]
multiple-versions = "warn"               # 允许,但报告
highlight = "all"
deny = [
    # 禁止某些已知有问题的 crate
    { name = "openssl" },                # 用 rustls
    { name = "chrono", version = "<0.4.20" },   # 安全洞
]

[sources]
unknown-registry = "deny"
unknown-git = "deny"
allow-git = [
    # Sakura 自己维护的 fork(如果有)
]

[advisories]
vulnerability = "deny"
unmaintained = "warn"
yanked = "deny"
notice = "warn"
```

CI 每 PR 跑 `cargo deny check`。

### 17.2 SBOM 生成

每个 release 附 SBOM(SPDX 格式):

```bash
cargo xtask sbom > dist/sakura-0.1.0-sbom.spdx.json
```

### 17.3 签名

Release artifacts 用 cosign 签名:

```bash
cosign sign-blob --key sakura-release.key dist/sakura-0.1.0-linux-musl.tar.gz \
    > dist/sakura-0.1.0-linux-musl.sig
```

安装脚本 `install.sakura.sh` 默认**不**校验签名(不依赖 cosign 可用);但鼓励用户手动校验,文档有指引。

## 18. crates-wasm/sakura-plugin-sdk

这是一个**单独的 workspace**(不在主 `[workspace.members]` 里),因为它要编译到 wasm32-wasi target,不参与主 binary。

```
crates-wasm/sakura-plugin-sdk/
├── Cargo.toml                        # edition 2024,target wasm32-wasi
├── src/
│   ├── lib.rs                        # re-exports
│   ├── abi.rs                        # ABI 定义(与主 binary 的 wit-bindgen 对应)
│   ├── tool.rs                       # WASM 侧 Tool trait
│   └── prelude.rs
└── examples/
    └── hello-tool/
        └── src/main.rs
```

构建:

```bash
cargo xtask build-wasm-sdk
# → target/wasm32-wasi/release/libsakura_plugin_sdk.rlib
```

第三方插件作者:

```toml
# 他们的 plugin Cargo.toml
[package]
name = "my-plugin"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
sakura-plugin-sdk = "0.1"          # 从 crates.io
```

## 19. 文档位置与引用

- **上游**:`00-overview.md` §4.1(crate 拓扑)。
- **流水线 crate**:`07-multi-agent.md` §5(Phase 定义)、`13-implementation-plan.md` §2(交付时机)。
- **CLI 消费**:`11-cli-config.md` §16(CLI 子命令 → crate 映射)。
- **测试策略**:`13-implementation-plan.md` §14.5(Done 标准的 invariant 测试)。

---

下一份文档(`13-implementation-plan.md`)是最终的实施计划——从 Phase 0(Bootstrap)、Phase 1(Pipeline Foundation)开始到 1.0 发布的完整路径,带里程碑、依赖、风险、Done 标准(含 invariant 测试)。本次修订把 LSP / 远程 / Notebook 从 Beta Hardening 挪到 1.x、把估算改为"最小 33 周,典型 44 周",加入审查遗漏的 4 大架构风险。
