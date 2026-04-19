# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 项目状态

Sakura Code 是一个 Rust 原生、provider 无关、多 Agent 优先的终端编码工具,吸收 Claude Code 的单 Agent 能力与 Trellis 的多 Agent 流水线。**v1.0 设计阶段已完成,即将开始 Phase 0(Bootstrap)实施**——仓库里目前还没有 Rust 代码。

## 仓库布局

| 路径 | 性质 |
|------|------|
| `docs/00-17/` | 权威设计文档(简体中文),所有架构决策的唯一真相来源 |
| `.trellis/` | Trellis workflow 脚手架(tasks、spec、workspace、Python 脚本) |
| `.claude/` | Claude Code 配置(hooks、agents、slash commands) |
| `.agents/skills/` | 占位(暂空) |
| `ClaudeCode-main/` | **只读参考**:Claude Code TypeScript 源树(1987 个 TS 文件) |
| `Trellis-main/` | **只读参考**:Trellis CLI 源树 |
| `deep-dive-claude-code-main/` | **只读参考**:Claude Code book 式分析 |
| `AGENTS.md` | Trellis 生成的托管块,由 `trellis update` 刷新 |

**参考树不要直接复用代码**。用 Rust 原生方式重写,避免被视为 derivative(见 `memory/user_preferences.md`)。

## 设计文档阅读顺序

1. `docs/00-overview.md` — 项目总览、**§14 运行时不变量**、§5.1 性能预算、§2.5 权限哲学
2. `docs/12-project-structure.md` — workspace 布局、**§3 crate 依赖方向(定死)**、feature flag 矩阵
3. `docs/13-implementation-plan.md` — Phase 0-12 路线图、每 phase 的 Done 标准、M1-M10 里程碑
4. `docs/11-cli-config.md` — CLI 子命令 + 配置加载层叠
5. 按需读:`01` agent loop、`02` providers、`03` tools、`04` context、`05` permissions、`06` MCP、`07` multi-agent、`08` session/memory、`09` plugins/skills、`10` TUI、`14-17` 审查与融合

实施偏离设计必须更新对应 `docs/`,大变化开 ADR(`docs/adr/`);见 `13-implementation-plan.md` §24。

## 架构不变量(编译期锁死)

四个 enum 定义在 `sakura-proto/src/invariants.rs`,违反即编译失败:

- `PhaseStateOwner::PipelineEngineOnly` — 只有 `PipelineEngine` 能改 `task.state.current`。Hook 只能返回 `HookEffect::RequestPhaseAdvance`,不能持有 `TaskStore`。
- `TaskSourceOfTruth::RepoTaskDir` — `task.json` 只存在主 repo,**不**复制进 worktree。worktree 用 `.sakura/.current-task-ref` 反向找主 repo。
- `AgentEmbedding::{Standalone, PipelinePhase}` — `PipelinePhase` 要求 `EngineConfig::pipeline_ctx.is_some()`,构造时校验。
- `HookEffect` — Hook `handle()` 只返回 effect 值,没有可变状态访问。

**Crate DAG(单向)**:`sakura-cli → sakura-pipeline → sakura-agent`。`sakura-agent` 绝不依赖 `sakura-pipeline` / `sakura-task` / `sakura-worktree` / `sakura-registry`;跨边界数据走 `sakura-proto`(叶 crate)。`cargo xtask check-dag` 在 CI 判环,任何 PR 引入循环直接失败。

## 6 阶段流水线(架构核心)

`Research → Plan → Implement → Check → Finish → CreatePr`:

- 每个 phase 对应一个 `AgentRole`,可用不同 provider/model
- 状态机**不可逆转**
- `PipelineEngine` 是 phase 状态的唯一所有者
- **Ralph Loop**:check/finish phase 后跑 `verify` 命令(如 `pnpm lint`、`pnpm test`),失败时 `SubagentStop` hook 返回 `HookOutcome::VerifierDeny`,强制 agent 继续

## Phase 0 Done 标准(实施起点)

见 `docs/13-implementation-plan.md` §2 和 §22.1。Phase 0 只建 workspace 骨架,**无业务逻辑**。全部必须绿才进 Phase 1:

```bash
cargo check --all-targets
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test                                # 含 tests/invariants/
cargo xtask check-dag                     # crate 依赖无环
cargo xtask check-invariants              # 四个 enum 的 variant 数校验
cargo doc --no-deps --all-features        # 无 warning
cargo xtask size --profile core           # ≤ 15 MB
```

MSRV 锁 **Rust 1.82**,**edition 2024**。

## Trellis Workflow(工作管理命令)

Python 脚本,**AI 不执行 `git commit`**——人类 commit 后 AI 用 `add_session.py` 记录。

```bash
python3 ./.trellis/scripts/get_context.py             # 读当前 session 上下文
python3 ./.trellis/scripts/task.py list               # 列出活跃 task
python3 ./.trellis/scripts/task.py create "<title>" --slug <slug>
python3 ./.trellis/scripts/task.py finish
python3 ./.trellis/scripts/task.py archive <slug>
python3 ./.trellis/scripts/add_session.py --title "..." --commit "<hash>"
```

- 当前 developer:`sukiria`(见 `.trellis/.developer`)
- 当前 task:`.trellis/tasks/00-bootstrap-guidelines/`
- 个人 journal:`.trellis/workspace/sukiria/journal-N.md`——**最大 2000 行/文件**,超了要 rotate
- Commit 格式:`<type>(<scope>): description`,type ∈ {feat, fix, docs, refactor, test, chore}

## Slash Commands

`.claude/commands/trellis/` 下的项目级命令:`start`、`finish-work`、`break-loop`、`check-cross-layer`、`check-backend`、`check-frontend`、`before-backend-dev`、`before-frontend-dev`、`record-session`、`update-spec`、`onboard`、`parallel`、`brainstorm`、`integrate-skill`、`create-command`。

## Claude Code Hooks 说明

`.claude/settings.json` 激活了三个 Python hook:`session-start.py`、`inject-subagent-context.py`、`ralph-loop.py`。这些是 **Claude Code 兼容层**,不是 Sakura 本体;Sakura 的 `ContextInjector` / `RalphVerifier` 最终是 `RustHook` trait 的 impl(`docs/09-plugins-skills.md` §10.5),迁移由 `sakura claude-compat` 命令完成。

## 五个最大雷(已落到具体 phase 的 Done 标准)

见 `docs/13-implementation-plan.md` §17:

1. **Phase 状态双权威** → Phase 1 `PhaseStateOwner` enum + `tests/invariants/phase_state_owner.rs`
2. **MCP stdio framing 错误**(LSP-style,不是 newline JSON)→ Phase 7 `tests/mcp/framing.rs`
3. **Agent/Task delegated 权限洞** → Phase 3-4 `SideEffects::Delegated(DelegatedScope)` + 审批路径
4. **task.json 双写源** → Phase 1 `TaskSourceOfTruth` enum
5. **worktree 磁盘爆炸** → Phase 1 `CopyStrategy::{Copy, Hardlink, BindMount}`(默认 hardlink)

## 语言约定

- 设计文档(`docs/`):简体中文
- 代码 + 注释 + 错误信息 + spec/:English
- `.trellis/workspace/` journal:English(Trellis 原则,见 `workspace/index.md`)
