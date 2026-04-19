# 15. 融合设计 · Sakura Code × Trellis

> **本文目标**：把 Trellis 的核心模式融入 Sakura Code 的 Rust 原生架构，形成一套统一的、可执行的、在工程上优于两者原型的设计蓝图。

---

## 目录

1. [融合动机与大局观](#1-融合动机与大局观)
2. [对现有 docs 00-13 的影响评估](#2-对现有-docs-00-13-的影响评估)
3. [七大核心借鉴模式](#3-七大核心借鉴模式)
4. [Rust 重构：阶段流水线 Phase Pipeline](#4-rust-重构阶段流水线-phase-pipeline)
5. [Rust 重构：Hook 驱动的上下文注入](#5-rust-重构hook-驱动的上下文注入)
6. [Rust 重构：Ralph Loop 自验证](#6-rust-重构ralph-loop-自验证)
7. [Rust 重构：Worktree 隔离](#7-rust-重构worktree-隔离)
8. [Rust 重构：Agent Registry](#8-rust-重构agent-registry)
9. [Rust 重构：任务与上下文存储](#9-rust-重构任务与上下文存储)
10. [Rust 重构：Plan Agent 拒绝权](#10-rust-重构plan-agent-拒绝权)
11. [为什么 Rust 能做得更好](#11-为什么-rust-能做得更好)
12. [不照搬的东西](#12-不照搬的东西)
13. [新增模块与旧模块的关系](#13-新增模块与旧模块的关系)
14. [实施优先级](#14-实施优先级)
15. [对后续 docs 重写的指导](#15-对后续-docs-重写的指导)

---

## 1. 融合动机与大局观

### 1.1 Claude Code + Trellis 的互补关系

Sakura Code 在最初规划（docs 00-13）时主要参考了 Claude Code 的架构。Claude Code 是一个**优秀的单 Agent 引擎**：token 流式输出、context compaction、permission pipeline、MCP、hooks、skills、plugins。但它**对长任务、多Agent、真正的自动化**力不从心——`AgentTool` 这个子agent 功能沦为 228 KB 的单体文件就是明证。

Trellis 则恰恰反过来：它**不发明引擎**（依赖 Claude/Codex/其他），但它**把单 Agent 引擎组装成多Agent流水线**，解决了：
- 长任务的上下文爆炸 → 分阶段
- AI 的自觉性缺失 → Hook 强制注入
- AI 的不诚实 → Ralph Loop 外部验证
- 多任务的相互干扰 → Worktree 隔离

把两者的核心洞察融合，Sakura Code 可以成为一个**既强（单 Agent 能力不弱于 Claude Code）又稳（多 Agent 流水线不弱于 Trellis）** 的工具。

### 1.2 融合的一句话概括

> **Sakura Code = 一个 Rust 原生的 Claude-Code-class 单 Agent 引擎 + 一套 Trellis-class 的多 Agent 流水线协调层，并把 Python/TypeScript 胶水层替换为编译期类型安全的 Rust trait。**

### 1.3 这次融合引入的新概念

以下概念在 docs 00-13 中没有明确出现，需要在重写时加入：

| 新概念 | 来自 | 新 crate | 说明 |
|--------|------|---------|------|
| Phase Pipeline | Trellis | `sakura-pipeline` | 6 阶段状态机 |
| Worktree Manager | Trellis | `sakura-worktree` | 基于 git2 的 worktree CRUD |
| Agent Registry | Trellis | `sakura-registry` | agent 注册表（含 PID） |
| Task Store | Trellis | `sakura-task` | task.json + *.jsonl 存储 |
| Context Injector | Trellis | 已有 `sakura-hook` 扩展 | PreToolUse 改写 prompt |
| Ralph Loop | Trellis | 已有 `sakura-hook` 扩展 | SubagentStop 验证 |
| Plan Agent | Trellis | `sakura-agent` 扩展 | 有拒绝权的规划 agent |
| Agent Role | Trellis | `sakura-agent` 扩展 | research/plan/implement/check/debug |

这 8 个新概念是 Trellis 对 Sakura 的主要贡献。

---

## 2. 对现有 docs 00-13 的影响评估

我逐一检查了 docs/ 下的每个文档，下表列出需要补充的部分：

| 文档 | 原主题 | 需补充内容 | 改动幅度 |
|------|--------|-----------|---------|
| 00-overview.md | 项目总览 | 引入 Phase Pipeline 概念、多Agent第一原则 | 中 |
| 01-agent-loop.md | Agent Loop | 区分"单次轮询"与"流水线中的一环"、Phase 状态机 | 中 |
| 02-model-providers.md | 模型适配 | role-based 模型选择（plan用opus、check用sonnet） | 小 |
| 03-tool-system.md | 工具系统 | 新增 `Task`、`TaskOutput`、`TaskStop` 工具 | 中 |
| 04-context-management.md | 上下文管理 | 新增 JSONL context injection 机制 | 大 |
| 05-permissions.md | 权限系统 | 无需大改，但要说明 Hook 驱动的注入 | 小 |
| 06-mcp.md | MCP | 无需改 | 无 |
| 07-multi-agent.md | 多Agent | **全面重写**——旧的 fork/teammate/swarm 三模型 + 新的 Phase Pipeline | 大 |
| 08-session-memory.md | 会话内存 | 区分 session 与 task 状态、加入 .current-task | 大 |
| 09-plugins-skills.md | 插件/Skill | 新增 Agent 定义格式（.md/.toml）、slash command 路径抽象 | 中 |
| 10-tui.md | TUI | 新增 pipeline 状态面板、Ralph Loop 迭代显示 | 中 |
| 11-cli-config.md | CLI 配置 | 新增 `sakura plan`、`sakura start`、`sakura cleanup` 子命令 | 中 |
| 12-project-structure.md | 项目结构 | 新增 8 个 crate（pipeline/worktree/registry/task 等） | 大 |
| 13-implementation-plan.md | 实施计划 | 插入"Phase 0: Pipeline Foundation"作为第一阶段 | 大 |

**总结**：有 6 个文档需要较大改动（04/07/08/12/13），其余文档中等或小幅调整。

---

## 3. 七大核心借鉴模式

以下 7 个模式是本次融合的重点。每个模式后面会有独立的小节详细说明 Rust 实现。

### 3.1 阶段流水线 Phase Pipeline

**Trellis 原型**：`task.json` 里的 `next_action` 数组 + `current_phase` 字段 + PreToolUse Hook 自动推进。

**Sakura 实现**：`sakura-pipeline` crate 提供 `Phase` enum + `PipelineState` struct + 转换规则。

### 3.2 Hook 驱动的上下文注入

**Trellis 原型**：`inject-subagent-context.py`（800 行 Python），在 PreToolUse 时改写 prompt 注入上下文。

**Sakura 实现**：`sakura-hook` 扩展 `ContextInjector` trait，在 `ToolDispatcher` 的 `before_run` 回调里改写 `Task` 工具的参数。

### 3.3 Ralph Loop 自验证

**Trellis 原型**：`ralph-loop.py`（400 行），在 SubagentStop 时跑 `pnpm lint && pnpm typecheck`，不通过就阻止停止。

**Sakura 实现**：`sakura-hook` 扩展 `SubagentStopVerifier` trait，执行 `worktree.yaml` 里的 `verify` 命令，通过 `tokio::process` 检查 exit code。

### 3.4 Worktree 隔离

**Trellis 原型**：`worktree.py` + `start.py` 用 `git worktree add` 创建隔离工作区，每个 agent 一个 branch。

**Sakura 实现**：`sakura-worktree` crate 用 `git2` crate 做 worktree CRUD，配合 `sakura-pipeline` 自动管理生命周期。

### 3.5 Agent Registry

**Trellis 原型**：`.trellis/workspace/<dev>/.agents/registry.json` 存所有活跃 agent。

**Sakura 实现**：`sakura-registry` crate 用 `serde_json` + `fs2::FileExt` 文件锁。

### 3.6 任务与上下文存储

**Trellis 原型**：`tasks/<MM>-<DD>-<slug>/task.json` + `*.jsonl`。

**Sakura 实现**：`sakura-task` crate 定义 `Task` struct + `ContextManifest` struct，schema 用 serde 派生。

### 3.7 Plan Agent 拒绝权

**Trellis 原型**：Plan Agent 可以判定需求不合格 → 写 REJECTED.md → exit。

**Sakura 实现**：`Agent` trait 有 `evaluate_requirement(&mut self, req: &str) -> RequirementVerdict` 方法；`RequirementVerdict::Reject { reason, suggestions }` 触发任务状态变更。

---

## 4. Rust 重构：阶段流水线 Phase Pipeline

### 4.1 核心类型

```rust
// crates/sakura-pipeline/src/lib.rs

use serde::{Serialize, Deserialize};
use chrono::{DateTime, Utc};

/// 流水线阶段枚举。每个枚举值对应 Trellis 的 next_action[].action。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// 头脑风暴：人机对话明确需求
    Brainstorm,
    /// 调研：搜代码找 spec
    Research,
    /// 规划：评估需求、创建 task 目录
    Plan,
    /// 实现：按 spec 编码
    Implement,
    /// 检查:跑 lint/typecheck
    Check,
    /// 调试：修 bug
    Debug,
    /// 完工：最终验证、更新 spec
    Finish,
    /// 创建 PR
    CreatePr,
    /// 记录会话
    RecordSession,
}

impl Phase {
    /// 返回该 phase 对应的 agent 角色
    pub fn agent_role(self) -> AgentRole {
        match self {
            Phase::Brainstorm => AgentRole::Human,
            Phase::Research => AgentRole::Research,
            Phase::Plan => AgentRole::Plan,
            Phase::Implement => AgentRole::Implement,
            Phase::Check | Phase::Finish => AgentRole::Check,
            Phase::Debug => AgentRole::Debug,
            Phase::CreatePr => AgentRole::Script,
            Phase::RecordSession => AgentRole::Script,
        }
    }

    /// 判断该 phase 的完成是否"阻塞式"(需要人工或外部验证)。
    pub fn is_blocking(self) -> bool {
        matches!(self, Phase::Brainstorm | Phase::CreatePr)
    }

    /// 返回默认超时（秒）。None 表示无超时。
    pub fn default_timeout(self) -> Option<u64> {
        match self {
            Phase::Implement => Some(30 * 60),  // 30 分钟
            Phase::Check => Some(15 * 60),      // 15 分钟
            Phase::Debug => Some(20 * 60),      // 20 分钟
            Phase::Research => Some(10 * 60),   // 10 分钟
            Phase::Brainstorm | Phase::CreatePr | Phase::RecordSession => None,
            _ => Some(10 * 60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    Human,
    Research,
    Plan,
    Implement,
    Check,
    Debug,
    Script,
}

/// 流水线定义，相当于 Trellis 的 `next_action` 数组。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineDef {
    pub phases: Vec<PhaseEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseEntry {
    pub index: u32,
    pub phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<u32>>,  // 支持 DAG（未来扩展）
}

impl PipelineDef {
    /// 默认线性流水线（最常见场景）。
    pub fn default_linear() -> Self {
        Self {
            phases: vec![
                PhaseEntry { index: 1, phase: Phase::Brainstorm, depends_on: None },
                PhaseEntry { index: 2, phase: Phase::Research, depends_on: None },
                PhaseEntry { index: 3, phase: Phase::Implement, depends_on: None },
                PhaseEntry { index: 4, phase: Phase::Check, depends_on: None },
                PhaseEntry { index: 5, phase: Phase::Finish, depends_on: None },
                PhaseEntry { index: 6, phase: Phase::CreatePr, depends_on: None },
            ],
        }
    }
}

/// 流水线当前状态（对应 Trellis 的 current_phase 字段）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineState {
    /// 当前阶段索引。0 表示未开始，1..=phases.len() 表示对应阶段。
    pub current: u32,
    /// 阶段开始时间，用于计算超时。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    /// 每个阶段的迭代次数（Ralph Loop 用）。
    #[serde(default)]
    pub iterations: std::collections::HashMap<u32, u32>,
}

impl PipelineState {
    pub fn new() -> Self {
        Self { current: 0, started_at: None, iterations: Default::default() }
    }

    /// 推进到下一阶段。如果已经是最后一阶段返回 Err。
    pub fn advance(&mut self, def: &PipelineDef) -> Result<Phase, PipelineError> {
        let next = self.current + 1;
        let entry = def.phases.iter().find(|e| e.index == next)
            .ok_or(PipelineError::AlreadyFinished)?;
        self.current = next;
        self.started_at = Some(Utc::now());
        Ok(entry.phase)
    }

    /// 系统级强制推进（Hook 调用，对应 Trellis 的 update_current_phase）。
    /// 根据 agent_role 找到下一个匹配的 phase 并更新。
    pub fn advance_to_role(
        &mut self,
        def: &PipelineDef,
        role: AgentRole,
    ) -> Option<Phase> {
        // 不推进的角色（debug、research 可以任意触发）
        if matches!(role, AgentRole::Debug | AgentRole::Research) {
            return None;
        }

        let next = def.phases.iter()
            .find(|e| e.index > self.current && e.phase.agent_role() == role)?;

        self.current = next.index;
        self.started_at = Some(Utc::now());
        Some(next.phase)
    }

    /// 增加当前阶段的迭代次数（Ralph Loop 用）。
    pub fn increment_iteration(&mut self) -> u32 {
        let count = self.iterations.entry(self.current).or_insert(0);
        *count += 1;
        *count
    }
}

#[derive(thiserror::Error, Debug)]
pub enum PipelineError {
    #[error("pipeline already finished")]
    AlreadyFinished,
    #[error("invalid phase transition from {from:?} to {to:?}")]
    InvalidTransition { from: u32, to: u32 },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}
```

### 4.2 流水线编排引擎

```rust
// crates/sakura-pipeline/src/engine.rs

use async_trait::async_trait;
use tokio::sync::mpsc;

/// 流水线引擎：负责按阶段顺序调度 agent、监控超时、处理失败。
pub struct PipelineEngine {
    pub def: PipelineDef,
    pub state: PipelineState,
    pub task_path: PathBuf,
    pub worktree: WorktreeHandle,
    pub registry: RegistryHandle,
    pub agent_factory: Box<dyn AgentFactory>,
}

#[async_trait]
pub trait AgentFactory: Send + Sync {
    /// 创建一个处于指定角色的 agent 实例。
    /// 返回 AgentHandle 封装子进程 PID + 日志文件 + session id。
    async fn spawn(
        &self,
        role: AgentRole,
        worktree: &Path,
        context: AgentContext,
    ) -> Result<AgentHandle, PipelineError>;
}

pub struct AgentHandle {
    pub pid: u32,
    pub session_id: Option<String>,
    pub log_file: PathBuf,
    pub stopped_rx: mpsc::Receiver<AgentExitStatus>,
}

pub struct AgentContext {
    pub task_dir: PathBuf,
    pub prd_content: Option<String>,
    pub injected_files: Vec<InjectedFile>,  // 来自 jsonl
    pub prompt: String,
}

pub struct InjectedFile {
    pub path: PathBuf,
    pub reason: String,
    pub content: String,
}

pub enum AgentExitStatus {
    Success,
    Failed(String),
    Timeout,
    Killed,
}

impl PipelineEngine {
    pub async fn run_to_completion(&mut self) -> Result<(), PipelineError> {
        loop {
            // 1. 推进到下一阶段
            let phase = match self.state.advance(&self.def) {
                Ok(p) => p,
                Err(PipelineError::AlreadyFinished) => break,
                Err(e) => return Err(e),
            };

            tracing::info!(phase = ?phase, "starting phase");

            // 2. 保存状态
            self.save_state().await?;

            // 3. 特殊处理：CreatePr 和 RecordSession 不走 agent，走脚本
            if matches!(phase, Phase::CreatePr | Phase::RecordSession) {
                self.run_script_phase(phase).await?;
                continue;
            }

            // 4. 准备 agent context
            let role = phase.agent_role();
            let context = self.prepare_context(role).await?;

            // 5. 启动 agent
            let handle = self.agent_factory.spawn(role, &self.worktree.path, context).await?;
            self.registry.add_agent(&handle).await?;

            // 6. 等待完成（带超时）
            let status = self.wait_with_timeout(&handle, phase.default_timeout()).await?;

            // 7. 处理结果
            match status {
                AgentExitStatus::Success => {
                    tracing::info!(phase = ?phase, "phase completed");
                }
                AgentExitStatus::Failed(reason) => {
                    tracing::error!(phase = ?phase, reason, "phase failed");
                    return Err(PipelineError::PhaseFailed { phase, reason });
                }
                AgentExitStatus::Timeout => {
                    tracing::warn!(phase = ?phase, "phase timed out");
                    // 这里可以根据配置决定重试、跳过或中止
                    return Err(PipelineError::PhaseTimeout { phase });
                }
                AgentExitStatus::Killed => {
                    return Err(PipelineError::PhaseKilled { phase });
                }
            }

            self.registry.remove_agent(handle.pid).await?;
        }
        Ok(())
    }
}
```

### 4.3 设计决策说明

1. **为什么用 enum 而不是字符串？**
   Trellis 用字符串（`"implement"`、`"check"`）因为 Python 动态类型。Rust 用 enum 保证编译期穷举：加新 phase 必须改所有 match，compiler 告诉你哪里还没处理。

2. **为什么 `PipelineState::iterations` 用 HashMap？**
   Ralph Loop 需要跟踪每个阶段的迭代次数（比如 check phase 跑了几次）。HashMap 允许稀疏存储——未达到的阶段不占空间。

3. **为什么 `PipelineEngine::run_to_completion` 返回 Result 而不是 Stream？**
   因为流水线的事件流（每个 phase 开始/结束）应该通过 `tracing` + `mpsc::Sender<PipelineEvent>` 上报，而不是返回 Stream。Stream 会让取消语义更复杂（见 [01-agent-loop.md] 第 3 节讨论）。

4. **为什么 `AgentFactory` 是 trait 而不是具体类型？**
   为了可以插入不同的 AI 平台（Claude Code、Codex、远程 API 等）。Sakura 默认只有一个 `SakuraAgentFactory`，但 trait 留了扩展点。

---

## 5. Rust 重构：Hook 驱动的上下文注入

### 5.1 ContextInjector trait

```rust
// crates/sakura-hook/src/context_injector.rs

use async_trait::async_trait;

/// PreToolUse hook 的上下文注入器。
/// 相当于 Trellis 的 inject-subagent-context.py。
#[async_trait]
pub trait ContextInjector: Send + Sync {
    /// 被调用时机：`Task` 或 `Agent` 工具的 PreToolUse 事件。
    /// 返回 Some(new_prompt) 表示改写 prompt；返回 None 表示不改。
    async fn inject(
        &self,
        ctx: &InjectionContext,
    ) -> Result<Option<String>, InjectionError>;
}

pub struct InjectionContext<'a> {
    pub tool_name: &'a str,           // "Task" 或 "Agent"
    pub subagent_role: AgentRole,     // 目标 agent 角色
    pub original_prompt: &'a str,
    pub task_dir: Option<&'a Path>,
    pub project_root: &'a Path,
    pub is_finish_phase: bool,        // prompt 包含 "[finish]"
}

#[derive(thiserror::Error, Debug)]
pub enum InjectionError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("missing task: {0}")]
    MissingTask(String),
    #[error("missing context: {0}")]
    MissingContext(String),
}
```

### 5.2 默认实现：SakuraContextInjector

```rust
// crates/sakura-hook/src/default_injector.rs

pub struct SakuraContextInjector {
    pub task_store: Arc<dyn TaskStore>,
    pub file_reader: Arc<dyn FileReader>,
}

#[async_trait]
impl ContextInjector for SakuraContextInjector {
    async fn inject(&self, ctx: &InjectionContext) -> Result<Option<String>, InjectionError> {
        // 1. 判断角色
        let role = ctx.subagent_role;

        // 2. 需要 task_dir 的角色
        if matches!(role, AgentRole::Implement | AgentRole::Check | AgentRole::Debug) {
            let task_dir = ctx.task_dir.ok_or_else(||
                InjectionError::MissingTask(role.to_string()))?;

            // 3. 系统级推进 phase（Hook 的核心职责之一）
            if !matches!(role, AgentRole::Debug | AgentRole::Research) {
                self.task_store.advance_to_role(task_dir, role).await?;
            }
        }

        // 4. 读上下文并构造新 prompt
        let context = match role {
            AgentRole::Implement => self.build_implement_context(ctx).await?,
            AgentRole::Check if ctx.is_finish_phase => self.build_finish_context(ctx).await?,
            AgentRole::Check => self.build_check_context(ctx).await?,
            AgentRole::Debug => self.build_debug_context(ctx).await?,
            AgentRole::Research => self.build_research_context(ctx).await?,
            _ => return Ok(None),  // Plan、Human、Script 不注入
        };

        if context.is_empty() {
            return Ok(None);
        }

        // 5. 构造 prompt
        let prompt = self.build_prompt(role, &context, ctx.original_prompt);
        Ok(Some(prompt))
    }
}

impl SakuraContextInjector {
    async fn build_implement_context(
        &self, ctx: &InjectionContext,
    ) -> Result<String, InjectionError> {
        let task_dir = ctx.task_dir.unwrap();
        let mut parts = Vec::new();

        // 1. 读 implement.jsonl（或 fallback 到 spec.jsonl）
        let entries = self.task_store.read_context_manifest(task_dir, "implement").await?;
        let entries = if entries.is_empty() {
            self.task_store.read_context_manifest(task_dir, "spec").await?
        } else {
            entries
        };
        for entry in entries {
            let content = self.file_reader.read_resolved(&entry).await?;
            parts.push(format!("=== {} ({}) ===\n{}", entry.path.display(), entry.reason, content));
        }

        // 2. 读 prd.md
        if let Some(prd) = self.file_reader.read_if_exists(&task_dir.join("prd.md")).await? {
            parts.push(format!("=== {}/prd.md (Requirements) ===\n{}",
                task_dir.display(), prd));
        }

        // 3. 读 info.md
        if let Some(info) = self.file_reader.read_if_exists(&task_dir.join("info.md")).await? {
            parts.push(format!("=== {}/info.md (Technical Design) ===\n{}",
                task_dir.display(), info));
        }

        Ok(parts.join("\n\n"))
    }

    fn build_prompt(&self, role: AgentRole, context: &str, original: &str) -> String {
        match role {
            AgentRole::Implement => format!(include_str!("prompts/implement.md"),
                context = context, task = original),
            AgentRole::Check => format!(include_str!("prompts/check.md"),
                context = context, task = original),
            // ...
            _ => original.to_string(),
        }
    }
}
```

### 5.3 prompt 模板

把 prompt 模板放到 `crates/sakura-hook/src/prompts/` 下，用 `include_str!` 编译时嵌入：

```markdown
<!-- crates/sakura-hook/src/prompts/implement.md -->
# Implement Agent Task

You are the Implement Agent in the Sakura multi-agent pipeline.

## Your Context

All the information you need has been prepared for you:

{context}

---

## Your Task

{task}

---

## Workflow

1. **Understand specs** - All dev specs are injected above, understand them
2. **Understand requirements** - Read requirements document and technical design
3. **Implement feature** - Implement following specs and design
4. **Self-check** - Ensure code quality against check specs

## Important Constraints

- Do NOT execute git commit, only code modifications
- Follow all dev specs injected above
- Report list of modified/created files when done
```

### 5.4 集成到 sakura-agent

`sakura-agent` 的 `ToolDispatcher` 在执行 `Task` 工具时调用注入器：

```rust
// crates/sakura-agent/src/tool_dispatcher.rs

impl ToolDispatcher {
    pub async fn dispatch(&self, call: ToolCall) -> Result<ToolResult, AgentError> {
        // 对 Task/Agent 工具，先跑 ContextInjector
        if matches!(call.tool_name.as_str(), "Task" | "Agent") {
            if let Some(new_prompt) = self.inject_context(&call).await? {
                let mut call = call;
                call.args["prompt"] = serde_json::Value::String(new_prompt);
                return self.run_tool(call).await;
            }
        }
        self.run_tool(call).await
    }
}
```

### 5.5 好处

对比 Trellis 的 Python Hook：

| 方面 | Trellis (Python) | Sakura (Rust) |
|------|-----------------|----------------|
| 启动开销 | 每次 ~50ms fork Python | 零开销（内联调用） |
| 错误处理 | try/except，错误易被吞 | Result 编译期强制处理 |
| 类型安全 | dict 动态访问 | struct 静态字段 |
| 跨平台 | Python 版本差异 | 单静态二进制 |
| 可测试性 | 需要子进程模拟 | 纯函数，易单测 |
| 并发 | 进程级隔离 | async/await |

---

## 6. Rust 重构：Ralph Loop 自验证

### 6.1 SubagentStopVerifier trait

```rust
// crates/sakura-hook/src/verifier.rs

#[async_trait]
pub trait SubagentStopVerifier: Send + Sync {
    /// 判断 subagent 能否停止。返回 Deny 会阻止停止、强制 agent 继续。
    async fn verify(&self, ctx: &VerifierContext) -> Result<VerifierDecision, VerifierError>;
}

pub struct VerifierContext<'a> {
    pub agent_role: AgentRole,
    pub task_dir: &'a Path,
    pub worktree: &'a Path,
    pub last_assistant_message: &'a str,
    pub iteration: u32,
    pub max_iterations: u32,
}

#[derive(Debug, Clone)]
pub enum VerifierDecision {
    Allow { reason: String },
    Deny { reason: String },
}
```

### 6.2 默认实现：RalphVerifier

```rust
// crates/sakura-hook/src/ralph_verifier.rs

pub struct RalphVerifier {
    pub worktree_config: WorktreeConfig,
    pub task_store: Arc<dyn TaskStore>,
}

#[async_trait]
impl SubagentStopVerifier for RalphVerifier {
    async fn verify(&self, ctx: &VerifierContext) -> Result<VerifierDecision, VerifierError> {
        // 1. 只对 check agent 应用
        if ctx.agent_role != AgentRole::Check {
            return Ok(VerifierDecision::Allow { reason: "not check agent".into() });
        }

        // 2. 安全上限
        if ctx.iteration >= ctx.max_iterations {
            return Ok(VerifierDecision::Allow {
                reason: format!("max iterations ({}) reached", ctx.max_iterations),
            });
        }

        // 3. 有 verify 命令就跑命令
        if !self.worktree_config.verify.is_empty() {
            let (passed, msg) = self.run_verify_commands(ctx.worktree).await?;
            return if passed {
                Ok(VerifierDecision::Allow { reason: "all verify commands passed".into() })
            } else {
                Ok(VerifierDecision::Deny {
                    reason: format!(
                        "iteration {}/{}. Verification failed:\n{}\n\nPlease fix and try again.",
                        ctx.iteration, ctx.max_iterations, msg
                    ),
                })
            };
        }

        // 4. fallback: 检查 completion markers
        let markers = self.read_completion_markers(ctx.task_dir, "check").await?;
        let missing: Vec<&str> = markers.iter()
            .filter(|m| !ctx.last_assistant_message.contains(m.as_str()))
            .map(|s| s.as_str())
            .collect();

        if missing.is_empty() {
            Ok(VerifierDecision::Allow { reason: "all markers found".into() })
        } else {
            Ok(VerifierDecision::Deny {
                reason: format!(
                    "iteration {}/{}. Missing markers: {}.\n\n{}",
                    ctx.iteration, ctx.max_iterations, missing.join(", "),
                    "IMPORTANT: You must ACTUALLY run the checks, not just output the markers."
                ),
            })
        }
    }
}

impl RalphVerifier {
    async fn run_verify_commands(
        &self, worktree: &Path,
    ) -> Result<(bool, String), VerifierError> {
        for cmd in &self.worktree_config.verify {
            let output = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .current_dir(worktree)
                .output()
                .await?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let error = if !stderr.is_empty() { stderr } else { stdout };
                let truncated = if error.len() > 500 {
                    format!("{}...", &error[..500])
                } else {
                    error.to_string()
                };
                return Ok((false, format!("Command failed: {cmd}\n{truncated}")));
            }
        }
        Ok((true, "all verify commands passed".into()))
    }

    async fn read_completion_markers(
        &self, task_dir: &Path, agent_role: &str,
    ) -> Result<Vec<String>, VerifierError> {
        let jsonl = task_dir.join(format!("{agent_role}.jsonl"));
        if !jsonl.is_file() {
            return Ok(vec!["ALL_CHECKS_FINISH".into()]);
        }

        let content = tokio::fs::read_to_string(&jsonl).await?;
        let mut markers = Vec::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() { continue; }
            if let Ok(entry) = serde_json::from_str::<ContextEntry>(line) {
                if let Some(reason) = entry.reason {
                    let marker = format!("{}_FINISH", reason.to_uppercase().replace(' ', "_"));
                    if !markers.contains(&marker) {
                        markers.push(marker);
                    }
                }
            }
        }
        if markers.is_empty() {
            markers.push("ALL_CHECKS_FINISH".into());
        }
        Ok(markers)
    }
}
```

### 6.3 集成到 Hook 系统

```rust
// crates/sakura-hook/src/registry.rs

impl HookRegistry {
    pub async fn on_subagent_stop(&self, event: SubagentStopEvent) -> HookDecision {
        let ctx = VerifierContext {
            agent_role: event.agent_role,
            task_dir: &event.task_dir,
            worktree: &event.worktree,
            last_assistant_message: &event.last_assistant_message,
            iteration: self.state.ralph_iteration(event.task_dir),
            max_iterations: 5,
        };

        for verifier in &self.verifiers {
            match verifier.verify(&ctx).await {
                Ok(VerifierDecision::Deny { reason }) => {
                    self.state.increment_ralph_iteration(event.task_dir);
                    return HookDecision::Block(reason);
                }
                Ok(VerifierDecision::Allow { .. }) => continue,
                Err(e) => {
                    tracing::error!(?e, "verifier failed");
                    // 验证器自己出错时，默认 allow（安全 fallback）
                }
            }
        }
        HookDecision::Allow
    }
}
```

### 6.4 Rust 实现的优势

1. **真的在跑命令**：`tokio::process::Command` 直接 exec，不需要 shell 脚本胶水。
2. **类型安全**：`VerifierDecision` enum 必须处理所有 variant。
3. **并发安全**：多个 verifier 可以并行跑（如果业务允许）。
4. **可组合**：多个 verifier 可以串联/并联；Trellis 的 Python 实现是单一的。

---

## 7. Rust 重构：Worktree 隔离

### 7.1 Worktree 抽象

```rust
// crates/sakura-worktree/src/lib.rs

use git2::{Repository, WorktreeAddOptions, Reference};

pub struct WorktreeManager {
    pub repo: Repository,
    pub config: WorktreeConfig,
    pub project_root: PathBuf,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorktreeConfig {
    pub worktree_dir: PathBuf,
    #[serde(default)]
    pub copy: Vec<String>,
    #[serde(default)]
    pub post_create: Vec<String>,
    #[serde(default)]
    pub verify: Vec<String>,
}

pub struct WorktreeHandle {
    pub path: PathBuf,
    pub branch: String,
    pub base_branch: String,
}

impl WorktreeManager {
    /// 创建 worktree（相当于 start.py 的 Step 1）。
    pub async fn create(&self, branch: &str) -> Result<WorktreeHandle, WorktreeError> {
        // 1. 记录当前分支作为 base
        let head = self.repo.head()?;
        let base_branch = head.shorthand()
            .ok_or(WorktreeError::NoBranch)?
            .to_string();

        // 2. 算出 worktree 路径
        let worktree_base = self.resolve_worktree_base()?;
        tokio::fs::create_dir_all(&worktree_base).await?;
        let worktree_path = worktree_base.join(branch);

        // 3. 用 git2 创建 worktree
        tokio::task::spawn_blocking({
            let repo = self.repo.path().to_owned();
            let branch = branch.to_string();
            let worktree_path = worktree_path.clone();
            move || {
                let repo = Repository::open(&repo)?;
                // 检查分支是否存在
                let branch_ref = format!("refs/heads/{branch}");
                let has_branch = repo.find_reference(&branch_ref).is_ok();

                let mut opts = WorktreeAddOptions::new();
                if !has_branch {
                    // 创建新分支
                    let head_commit = repo.head()?.peel_to_commit()?;
                    repo.branch(&branch, &head_commit, false)?;
                }
                let reference = repo.find_reference(&branch_ref)?;
                opts.reference(Some(&reference));
                repo.worktree(&branch, &worktree_path, Some(&opts))?;
                Ok::<_, git2::Error>(())
            }
        }).await??;

        // 4. 复制 copy 列表
        for item in &self.config.copy {
            let src = self.project_root.join(item);
            let dst = worktree_path.join(item);
            if src.is_file() {
                if let Some(parent) = dst.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::copy(&src, &dst).await?;
            }
        }

        // 5. 跑 post_create hooks
        for cmd in &self.config.post_create {
            let status = tokio::process::Command::new("sh")
                .arg("-c").arg(cmd)
                .current_dir(&worktree_path)
                .status().await?;
            if !status.success() {
                return Err(WorktreeError::PostCreateFailed(cmd.clone()));
            }
        }

        Ok(WorktreeHandle { path: worktree_path, branch: branch.into(), base_branch })
    }

    /// 删除 worktree。
    pub async fn remove(&self, handle: &WorktreeHandle, keep_branch: bool) -> Result<(), WorktreeError> {
        let path = handle.path.clone();
        let branch = handle.branch.clone();

        tokio::task::spawn_blocking({
            let repo_path = self.repo.path().to_owned();
            move || {
                let repo = Repository::open(&repo_path)?;
                // 用 git2 的 worktree prune
                let wt = repo.find_worktree(&branch)?;
                wt.prune(None)?;
                if !keep_branch {
                    let mut br = repo.find_branch(&branch, git2::BranchType::Local)?;
                    br.delete()?;
                }
                Ok::<_, git2::Error>(())
            }
        }).await??;

        // 物理删除目录（git2 不总是清理）
        if path.exists() {
            tokio::fs::remove_dir_all(&path).await?;
        }
        Ok(())
    }

    /// 列出所有 worktree。
    pub async fn list(&self) -> Result<Vec<WorktreeInfo>, WorktreeError> {
        // git worktree list --porcelain 解析
        let output = tokio::process::Command::new("git")
            .args(&["worktree", "list", "--porcelain"])
            .current_dir(&self.project_root)
            .output().await?;
        // ... 解析 porcelain 格式
        Ok(parse_porcelain(&output.stdout))
    }
}

#[derive(thiserror::Error, Debug)]
pub enum WorktreeError {
    #[error("git: {0}")]
    Git(#[from] git2::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("join: {0}")]
    Join(#[from] tokio::task::JoinError),
    #[error("post_create failed: {0}")]
    PostCreateFailed(String),
    #[error("no current branch")]
    NoBranch,
}
```

### 7.2 为什么用 git2 而不是 exec git

| 方面 | exec git | git2 crate |
|------|---------|-----------|
| 启动开销 | 每次 fork | 无 |
| 错误格式 | 字符串 stderr | 类型化 Error |
| 跨平台 | 依赖系统 git | 静态链接 libgit2 |
| 性能 | 进程启动 + 字符串解析 | 直接 API 调用 |
| 并发 | OK（各自 fork） | OK（spawn_blocking） |

但有一个坑：git2 的某些操作（比如 worktree 的某些子命令）不如命令行完整。Sakura 的策略是：**优先 git2，fallback exec git**。

### 7.3 worktree.yaml 解析

Trellis 自己写了一个简单 YAML 解析器避免外部依赖。Rust 可以直接用 `serde_yaml`：

```rust
// crates/sakura-worktree/src/config.rs

pub fn load_config(project_root: &Path) -> Result<WorktreeConfig, ConfigError> {
    let path = project_root.join(".sakura").join("worktree.yaml");
    if !path.is_file() {
        return Ok(WorktreeConfig::default());
    }
    let content = std::fs::read_to_string(&path)?;
    let config: WorktreeConfig = serde_yaml::from_str(&content)?;
    Ok(config)
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            worktree_dir: PathBuf::from("../sakura-worktrees"),
            copy: vec![".sakura/.developer".into()],
            post_create: vec![],
            verify: vec![],
        }
    }
}
```

---

## 8. Rust 重构：Agent Registry

### 8.1 Registry 类型与 API

```rust
// crates/sakura-registry/src/lib.rs

use serde::{Serialize, Deserialize};
use std::path::{Path, PathBuf};
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEntry {
    pub id: String,
    pub worktree_path: PathBuf,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub task_dir: PathBuf,
    pub platform: String,
    pub role: AgentRole,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RegistryFile {
    pub agents: Vec<AgentEntry>,
    pub version: u32,
}

impl Default for RegistryFile {
    fn default() -> Self { Self { agents: vec![], version: 1 } }
}

pub struct Registry {
    path: PathBuf,
}

impl Registry {
    /// 从 `.sakura/workspace/<dev>/.agents/registry.json` 加载。
    pub fn open(project_root: &Path, developer: &str) -> Result<Self, RegistryError> {
        let dir = project_root.join(".sakura").join("workspace").join(developer).join(".agents");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("registry.json");
        if !path.is_file() {
            std::fs::write(&path, serde_json::to_vec_pretty(&RegistryFile::default())?)?;
        }
        Ok(Self { path })
    }

    /// 原子添加一个 agent（如 ID 已存在则替换）。
    pub async fn add(&self, agent: AgentEntry) -> Result<(), RegistryError> {
        self.with_lock(|mut file| {
            file.agents.retain(|a| a.id != agent.id);
            file.agents.push(agent);
            Ok(file)
        }).await
    }

    pub async fn remove_by_id(&self, id: &str) -> Result<(), RegistryError> {
        self.with_lock(|mut file| {
            file.agents.retain(|a| a.id != id);
            Ok(file)
        }).await
    }

    pub async fn get(&self, id: &str) -> Result<Option<AgentEntry>, RegistryError> {
        let file = self.load().await?;
        Ok(file.agents.into_iter().find(|a| a.id == id))
    }

    pub async fn list(&self) -> Result<Vec<AgentEntry>, RegistryError> {
        Ok(self.load().await?.agents)
    }

    /// 检查 agent 是否还活着（发 signal 0）。
    pub async fn is_alive(entry: &AgentEntry) -> bool {
        // Unix 上用 kill -0，Windows 上用 OpenProcess
        #[cfg(unix)]
        unsafe {
            libc::kill(entry.pid as i32, 0) == 0
        }
        #[cfg(windows)]
        {
            // Windows 实现省略
            true
        }
    }

    /// 带文件锁的原子读-改-写。
    async fn with_lock<F>(&self, f: F) -> Result<(), RegistryError>
    where F: FnOnce(RegistryFile) -> Result<RegistryFile, RegistryError> + Send + 'static,
    {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            use fs2::FileExt;
            let file = std::fs::OpenOptions::new()
                .read(true).write(true).create(true)
                .open(&path)?;
            file.lock_exclusive()?;

            let mut buf = String::new();
            use std::io::{Read, Seek, Write};
            let mut f2 = std::fs::File::open(&path)?;
            f2.read_to_string(&mut buf)?;
            let current: RegistryFile = if buf.is_empty() {
                RegistryFile::default()
            } else {
                serde_json::from_str(&buf)?
            };

            let updated = f(current)?;

            let new_content = serde_json::to_string_pretty(&updated)?;
            let mut f3 = std::fs::File::create(&path)?;
            f3.write_all(new_content.as_bytes())?;

            file.unlock()?;
            Ok::<_, RegistryError>(())
        }).await??;
        Ok(())
    }

    async fn load(&self) -> Result<RegistryFile, RegistryError> {
        let path = self.path.clone();
        let content = tokio::fs::read_to_string(&path).await?;
        Ok(serde_json::from_str(&content)?)
    }
}
```

### 8.2 Rust 实现比 Python 强在哪

Trellis 的 `registry.py` **没有文件锁**——依赖"单用户不会并发操作"的假设。Sakura 用 `fs2::FileExt::lock_exclusive()` 加锁：
- Linux 上是 `flock(LOCK_EX)`
- Windows 上是 `LockFileEx`
- macOS 上是 `flock`

跨平台、零竞态。代码加 10 行，可靠性提升一个数量级。

### 8.3 进程存活检查的语义

`kill -0` 在 Unix 上是"发送 0 号信号"，实际不发信号但检查目标是否存在。Rust 的 `libc::kill(pid, 0)` 直接对应。返回 0 表示存在，`-1` 表示不存在或权限不足。

Windows 上需要 `OpenProcess(PROCESS_QUERY_INFORMATION, ...)`，如果返回 NULL 就是不存在。

---

## 9. Rust 重构：任务与上下文存储

### 9.1 Task 结构

```rust
// crates/sakura-task/src/lib.rs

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Planning,
    InProgress,
    Review,
    Completed,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevType { Backend, Frontend, Fullstack }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Priority { P0, P1, P2, P3 }
```

### 9.2 Context Manifest（对应 jsonl）

```rust
// crates/sakura-task/src/manifest.rs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEntry {
    pub file: Option<PathBuf>,
    pub path: Option<PathBuf>,  // 别名
    #[serde(default = "default_entry_type")]
    pub r#type: EntryType,
    pub reason: Option<String>,
}

fn default_entry_type() -> EntryType { EntryType::File }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryType {
    File,
    Directory,
}

impl ContextEntry {
    pub fn resolve_path(&self) -> Option<&Path> {
        self.file.as_deref().or(self.path.as_deref())
    }
}

pub struct ContextManifest {
    pub path: PathBuf,
    pub entries: Vec<ContextEntry>,
}

impl ContextManifest {
    pub async fn load(task_dir: &Path, agent_name: &str) -> Result<Self, ManifestError> {
        let path = task_dir.join(format!("{agent_name}.jsonl"));
        if !path.is_file() {
            return Ok(Self { path, entries: vec![] });
        }
        let content = tokio::fs::read_to_string(&path).await?;
        let mut entries = Vec::new();
        for (line_no, line) in content.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() { continue; }
            match serde_json::from_str::<ContextEntry>(line) {
                Ok(e) => entries.push(e),
                Err(e) => {
                    tracing::warn!(line = line_no + 1, error = ?e, "skipping malformed entry");
                }
            }
        }
        Ok(Self { path, entries })
    }

    pub async fn append(&self, entry: ContextEntry) -> Result<(), ManifestError> {
        use tokio::io::AsyncWriteExt;
        let mut file = tokio::fs::OpenOptions::new()
            .append(true).create(true).open(&self.path).await?;
        let line = serde_json::to_string(&entry)?;
        file.write_all(line.as_bytes()).await?;
        file.write_all(b"\n").await?;
        Ok(())
    }
}
```

### 9.3 TaskStore trait

```rust
#[async_trait]
pub trait TaskStore: Send + Sync {
    async fn create(&self, req: CreateTaskRequest) -> Result<Task, TaskError>;
    async fn get(&self, task_id: &str) -> Result<Option<Task>, TaskError>;
    async fn update(&self, task_id: &str, f: Box<dyn FnOnce(&mut Task) + Send>) -> Result<(), TaskError>;
    async fn archive(&self, task_id: &str) -> Result<(), TaskError>;
    async fn list_active(&self) -> Result<Vec<Task>, TaskError>;
    async fn advance_to_role(&self, task_dir: &Path, role: AgentRole) -> Result<Option<Phase>, TaskError>;
    async fn read_context_manifest(&self, task_dir: &Path, agent_name: &str)
        -> Result<Vec<ContextEntry>, TaskError>;
    async fn append_context(&self, task_dir: &Path, agent_name: &str, entry: ContextEntry)
        -> Result<(), TaskError>;
    async fn set_current_task(&self, task_ref: Option<&str>) -> Result<(), TaskError>;
    async fn get_current_task(&self) -> Result<Option<String>, TaskError>;
}
```

### 9.4 目录命名与 slug

```rust
use regex::Regex;

pub fn slugify(title: &str) -> String {
    let re_non_alpha = Regex::new(r"[^a-z0-9]").unwrap();
    let re_multi_dash = Regex::new(r"-+").unwrap();
    let result = title.to_lowercase();
    let result = re_non_alpha.replace_all(&result, "-");
    let result = re_multi_dash.replace_all(&result, "-");
    result.trim_matches('-').to_string()
}

pub fn generate_task_dir_name(slug: &str, date: NaiveDate) -> String {
    format!("{:02}-{:02}-{slug}", date.month(), date.day())
}
```

---

## 10. Rust 重构：Plan Agent 拒绝权

### 10.1 需求评估类型

```rust
// crates/sakura-agent/src/plan.rs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RequirementVerdict {
    Accept,
    Reject(RejectionReason),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RejectionReason {
    pub category: RejectionCategory,
    pub details: String,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionCategory {
    UnclearOrVague,
    IncompleteInformation,
    OutOfScope,
    PotentiallyHarmful,
    TooLarge,
}
```

### 10.2 PlanAgent trait

```rust
#[async_trait]
pub trait PlanAgent: Send + Sync {
    async fn evaluate(&self, req: &str) -> Result<RequirementVerdict, PlanError>;
    async fn execute_plan(
        &self, req: &str, task: &mut Task, verdict: &RequirementVerdict
    ) -> Result<(), PlanError>;
}
```

### 10.3 AI 驱动的 Plan Agent

```rust
pub struct AiPlanAgent {
    pub provider: Arc<dyn ModelProvider>,
    pub model: String,
}

#[async_trait]
impl PlanAgent for AiPlanAgent {
    async fn evaluate(&self, req: &str) -> Result<RequirementVerdict, PlanError> {
        // 用特殊 system prompt 让 AI 返回结构化 verdict
        let prompt = format!(include_str!("prompts/plan_evaluator.md"), requirement = req);
        let response = self.provider.complete(&prompt, &[]).await?;

        // 解析 AI 返回的 JSON（response_format 让 AI 直接返回 JSON）
        let verdict: RequirementVerdict = serde_json::from_str(&response)?;
        Ok(verdict)
    }

    async fn execute_plan(
        &self, req: &str, task: &mut Task, verdict: &RequirementVerdict,
    ) -> Result<(), PlanError> {
        match verdict {
            RequirementVerdict::Reject(reason) => {
                task.status = TaskStatus::Rejected;
                self.write_rejected_md(&task, reason).await?;
                Ok(())
            }
            RequirementVerdict::Accept => {
                // 正常流程：创建 prd.md、jsonl、设置 branch 等
                // ...
                Ok(())
            }
        }
    }
}
```

### 10.4 CLI 集成

```bash
# 等价于 Trellis 的 plan.py
sakura plan \
  --name user-auth \
  --type backend \
  --requirement "Add JWT authentication to /api/v1/users/*"
```

实现：
```rust
// crates/sakura-cli/src/commands/plan.rs

pub async fn cmd_plan(args: PlanArgs) -> Result<(), CliError> {
    let project_root = detect_project_root()?;
    let task_store = SakuraTaskStore::open(&project_root)?;

    // 1. 创建 task（status=planning）
    let mut task = task_store.create(CreateTaskRequest {
        title: args.requirement.clone(),
        slug: args.name.clone(),
        dev_type: args.dev_type,
        priority: args.priority,
    }).await?;

    // 2. 启动 plan agent
    let plan_agent = AiPlanAgent::default();
    let verdict = plan_agent.evaluate(&args.requirement).await?;
    plan_agent.execute_plan(&args.requirement, &mut task, &verdict).await?;

    task_store.save(&task).await?;

    // 3. 报告结果
    match verdict {
        RequirementVerdict::Reject(reason) => {
            eprintln!("=== PLAN REJECTED ===");
            eprintln!("Reason: {:?}", reason.category);
            eprintln!("Details: {}", reason.details);
            std::process::exit(1);
        }
        RequirementVerdict::Accept => {
            println!("Task directory: {}", task.worktree_path.as_ref().unwrap().display());
            println!("Next: sakura start .sakura/tasks/{}/", task.name);
        }
    }
    Ok(())
}
```

---

## 11. 为什么 Rust 能做得更好

### 11.1 启动速度

Trellis 的 Python Hook 每次调用要：
1. fork/exec Python 解释器（~30ms）
2. import pathlib, json, subprocess 等（~20ms）
3. 执行业务逻辑（~5ms）

合计 **~55ms**。一个 Task 工具调用叠加一次 Hook，就是 55ms 额外开销。用户如果并行跑 10 个子 agent，就是 550ms 延迟。

Sakura 的 Rust Hook：
1. 内联函数调用（~0ms）
2. 业务逻辑（~5ms）

合计 **~5ms**。快 10 倍以上。

### 11.2 二进制大小

Trellis 需要：
- Python 3.x 解释器
- git CLI
- gh CLI

加起来 300MB 以上。Sakura 通过 git2 + octocrab（GitHub API）静态链接，整个产物一个 15MB 的 `sakura` 二进制——**放在任何 Linux/Mac/Windows 上都能跑**。

### 11.3 类型安全

对比 Trellis 的 `read_jsonl_entries`：
```python
def read_jsonl_entries(base_path, jsonl_path):
    for line in f:
        try:
            item = json.loads(line)
            file_path = item.get("file") or item.get("path")
            entry_type = item.get("type", "file")
            # item 的类型是 dict，读什么字段全靠自觉
        except json.JSONDecodeError:
            continue
```

Sakura 的 Rust 等价：
```rust
impl ContextManifest {
    pub async fn load(...) -> Result<Self, ManifestError> {
        for line in content.lines() {
            match serde_json::from_str::<ContextEntry>(line) {
                Ok(e) => entries.push(e),  // 编译期保证字段存在
                Err(e) => tracing::warn!(...),
            }
        }
    }
}
```

`ContextEntry` 是 struct，字段缺失、类型错误在 deserialize 时就被捕获。不会出现"key 写错导致静默忽略"的 Python 陷阱。

### 11.4 并发安全

Trellis 的 Python `add_session.py`（500 行）手动管理 journal 文件的行数、切换、原子写。如果两个脚本同时跑，journal 可能错乱。

Sakura 用 `fs2` 加文件锁 + `tokio::fs` 异步 IO，天然支持多个进程同时操作任务目录——前提是都走 `TaskStore` API。

### 11.5 测试

Trellis 的 Python Hook 要测试，得：
1. 构造 fake stdin JSON
2. fork Python 进程
3. 读取 stdout 解析

Sakura 直接把 Hook 逻辑写成 async function，单测一行：
```rust
#[tokio::test]
async fn test_inject_implement_context() {
    let store = MockTaskStore::new();
    let reader = MockFileReader::new();
    let injector = SakuraContextInjector { task_store: store, file_reader: reader };
    let ctx = InjectionContext { /* ... */ };
    let result = injector.inject(&ctx).await.unwrap();
    assert!(result.is_some());
}
```

### 11.6 可观测性

Rust 有成熟的 `tracing` + `tracing-subscriber` + `opentelemetry` 生态。每个 phase、每个 hook、每个 worktree 操作都能自动产生 span 和 event。Trellis 的 Python 用 `print` + 日志文件，拼接困难。

---

## 12. 不照搬的东西

### 12.1 CLI 适配器（CLIAdapter）

**不照搬的理由**：Sakura 只有一个 CLI（sakura 自己）。它不需要适配 Claude Code、Codex、Cursor 的命令行差异——因为 Sakura **就是** AI 编码 CLI 本身。

**Sakura 对应物**：`sakura-agent` 直接调用 `sakura-provider`，没有中间的 CLI 层。

但是有一个**减弱版**的类比：多模型路由（见 `02-model-providers.md`）。用户可以配置 `plan role → Opus`、`implement role → Sonnet`、`check role → Haiku`，`sakura-agent` 根据 `AgentRole` 选 provider。这一点跟 Trellis 的 platform 选择在思想上类似，但层次不同。

### 12.2 多平台模板系统

**不照搬的理由**：Trellis 的 templates/ 是为了"**能跑在别人家的 AI 上**"。Sakura 本身就是 AI，没必要给 Cursor/Codex/Gemini 生成配置。

**Sakura 对应物**：内嵌 prompt 模板（`include_str!` + `format!` 插值）。所有模板编译进二进制，用户无感。

不过 Sakura **保留 Claude Code 兼容性**：
- `.claude/skills/` 里的 skill 可以直接用。
- `.claude/settings.json` 的 hook 配置可以读（但也有 `.sakura/settings.toml` 作为更推荐的格式）。
- `CLAUDE.md` 按官方文档解析。

这不是把 Sakura 打扮成 Claude Code，而是让从 Claude Code 迁移过来的用户**无缝过渡**。

### 12.3 Python Runtime

**不照搬的理由**：Python 是 Trellis 的妥协——它要让用户（谁都可能装过 Python）直接跑脚本，但 Python 的启动慢、依赖管理痛苦、跨平台坑多。

**Sakura 对应物**：全 Rust。所有 Trellis 做的 Python 工作（task CRUD、worktree 管理、状态监控、PR 创建）都在 Rust crate 里。用户只需要一个 `sakura` 二进制。

### 12.4 Simple YAML Parser

**不照搬的理由**：Trellis 自己写了一个 ~100 行的 YAML 解析器避免外部依赖。这导致它不支持锚点、引用、复杂结构。

**Sakura 对应物**：直接用 `serde_yaml`（成熟、功能完整、跨平台一致）。虽然增加了几百 KB 的二进制，但值得。

### 12.5 子模块（submodule）处理

**部分照搬**：Trellis 的 `create_pr.py` 花了半数代码处理子模块。这对 monorepo 项目有用，但对 Sakura 的 1.0 来说属于次要需求。

**Sakura 策略**：1.0 只支持单 repo；1.x 版本再加 submodule 支持。设计上留扩展点（`Task.package: Option<String>` 字段已在）。

### 12.6 Developer identity（.developer）

**照搬但改名**：Trellis 用 `.trellis/.developer` 区分"这是 alice 还是 bob"。Sakura 用 `.sakura/developer.toml` 做同样的事，但改成 TOML 格式并加入更多元数据：
```toml
name = "alice"
email = "alice@example.com"
role = "backend-engineer"
```

---

## 13. 新增模块与旧模块的关系

### 13.1 新增 crate 清单

| Crate | 依赖于 | 被依赖于 |
|-------|--------|---------|
| `sakura-pipeline` | `sakura-proto`, `sakura-util` | `sakura-agent`, `sakura-cli` |
| `sakura-worktree` | `git2`, `sakura-util` | `sakura-pipeline`, `sakura-cli` |
| `sakura-registry` | `serde_json`, `fs2`, `sakura-util` | `sakura-pipeline`, `sakura-cli` |
| `sakura-task` | `serde`, `chrono`, `sakura-util` | `sakura-pipeline`, `sakura-agent`, `sakura-cli` |

### 13.2 对既有 crate 的扩展

**sakura-agent**（已有）新增：
- `AgentRole` enum
- `PlanAgent` trait 实现
- `AgentFactory` trait 实现（调用 provider + 注册到 registry）

**sakura-hook**（已有）新增：
- `ContextInjector` trait + `SakuraContextInjector` 实现
- `SubagentStopVerifier` trait + `RalphVerifier` 实现
- `hook_registry` 支持注入器链

**sakura-cli**（已有）新增：
- `sakura plan` 子命令
- `sakura start` 子命令
- `sakura status` 子命令
- `sakura cleanup` 子命令
- `sakura create-pr` 子命令

**sakura-tui**（已有）新增：
- Pipeline status panel
- Ralph Loop iteration widget
- Worktree list view

### 13.3 新增 crate 的依赖图

```
sakura-cli
   │
   ├─> sakura-tui
   │      │
   │      └─> sakura-agent
   │             │
   │             ├─> sakura-provider
   │             ├─> sakura-tool
   │             ├─> sakura-permission
   │             ├─> sakura-context
   │             ├─> sakura-session
   │             ├─> sakura-hook ───> sakura-task
   │             ├─> sakura-skill
   │             ├─> sakura-plugin
   │             ├─> sakura-mcp
   │             ├─> sakura-pipeline ───> sakura-task, sakura-worktree, sakura-registry
   │             └─> sakura-task
   │
   └─> sakura-sdk
```

### 13.4 Feature flag 策略

为了让用户能按需裁剪，多Agent流水线放在 feature flag 后面：

```toml
# crates/sakura-cli/Cargo.toml
[features]
default = ["pipeline"]
pipeline = ["sakura-pipeline", "sakura-worktree", "sakura-registry", "sakura-task"]
```

如果用户不需要多Agent功能（比如只做 interactive REPL），可以：
```bash
cargo build --no-default-features
```

省 ~2MB 二进制 + 删除 git2 依赖。

---

## 14. 实施优先级

### 14.1 Phase 0: Pipeline Foundation（新增，放在最前面）

这是对 13-implementation-plan.md 最大的改动：**在 Phase 1（基础骨架）之前插入 Phase 0**。

**目标**：建立多Agent流水线的最小骨架，让后续所有功能都能挂到这个骨架上。

**交付物**：
- `sakura-task` crate：Task/ContextManifest/TaskStore API
- `sakura-pipeline` crate：Phase/PipelineState/PipelineEngine
- `sakura-worktree` crate：WorktreeManager CRUD
- `sakura-registry` crate：Registry 带锁
- `sakura-agent` 的 `AgentRole` + `AgentFactory` skeleton
- `sakura-cli` 的 `sakura plan` 和 `sakura start` 命令（mock agent，返回固定字符串）
- `sakura-hook` 的 `ContextInjector` trait（默认实现 no-op）

**验证**：能跑一个全 mock 的流水线——plan 阶段创建 task 目录、start 阶段创建 worktree、每个 phase 切换状态。

### 14.2 Phase 1-8: 原有计划

保持 13-implementation-plan.md 的原有顺序，但在对应阶段补充：

- **Phase 1 (基础骨架)**：保持
- **Phase 2 (provider)**：加 role-based 路由
- **Phase 3 (tool 系统)**：加 Task/TaskOutput/TaskStop 工具
- **Phase 4 (permission)**：保持
- **Phase 5 (context)**：加 JSONL context 读取
- **Phase 6 (session)**：加 task.json 持久化
- **Phase 7 (MCP)**：保持
- **Phase 8 (TUI)**：加 pipeline panel

### 14.3 Phase 9 (新增): Ralph Loop + Plan Agent 拒绝权

真正把 Hook 驱动的注入、Ralph 验证、plan 拒绝权实现起来。此前都是 stub。

### 14.4 Phase 10 (新增): PR 自动化

`sakura create-pr` 命令，集成 octocrab、gh CLI fallback、commit message 生成。

---

## 15. 对后续 docs 重写的指导

### 15.1 改写原则

**不是翻译**。是基于"已看过 Trellis + 已看过 Claude Code"的新视角，把原有内容重新阐释，把融合的要点织入每一节。

**不缩水**。原文 29K 就写 29K 以上。中文版应该**更多信息**，因为中文表达同样意思通常比英文短，多出来的空间要用新加的 Trellis insight 填满。

**代码全保留**。英文的 Rust 代码示例直接复用（变量名英文），但注释翻成中文。

**强决策理由**。每段设计决策都要说明"为什么这样做"——尤其是和 Trellis 对比时。

### 15.2 每篇文档的重点补充

| 文档 | 必须在重写时加入的 Trellis 要点 |
|------|-------------------------------|
| 00-overview | 多Agent流水线作为"一等公民"、Phase Pipeline 概念 |
| 01-agent-loop | "单轮 loop"与"流水线中的一环"的区分 |
| 02-model-providers | role-based 路由（plan→Opus, implement→Sonnet, check→Haiku） |
| 03-tool-system | Task/TaskOutput/TaskStop 三件套，以及它们如何与 Hook 配合 |
| 04-context-management | JSONL context manifest 格式、Hook 注入流程 |
| 05-permissions | Hook 如何被 permission 系统感知 |
| 06-mcp | 无需改 |
| 07-multi-agent | **全面重写**：流水线 Agent + 原有 fork/teammate/swarm |
| 08-session-memory | task.json 的角色、与 session 的关系、.current-task 指针 |
| 09-plugins-skills | Agent 定义格式、Slash Command 路径抽象 |
| 10-tui | Pipeline 状态面板、Ralph Loop 迭代显示、Task 列表 |
| 11-cli-config | `sakura plan`、`sakura start`、`sakura cleanup`、`sakura create-pr` |
| 12-project-structure | 4 个新 crate + 对现有 crate 的扩展 |
| 13-implementation-plan | Phase 0 放在最前面 |

### 15.3 措辞约定

- "Trellis" 首字母大写（它是产品名）
- "流水线" 统一用这个词，不用"管线"、"pipeline"
- "阶段" 对应 phase；"迭代" 对应 iteration；"循环" 对应 loop
- "工作区"对应 worktree（不用"工作树"）
- "注入器"对应 injector；"验证器"对应 verifier；"注册表"对应 registry
- "适配器"对应 adapter（但 Sakura 自己不用 CLIAdapter 这个概念）

---

## 结语

这份融合设计的核心主张是：

> **Sakura Code 不是 Claude Code 的 Rust 移植，也不是 Trellis 的 Rust 移植。它是两者的综合——拿 Claude Code 的单Agent引擎能力，加 Trellis 的多Agent流水线思维，用 Rust 的类型系统 + 性能 + 静态链接把这两者融合成一个比任一原型都强的工程。**

下一步就是按这份设计改写 docs 00-13。每份文档都会保留原有主题和结构，但在相应位置插入这份融合设计里提出的 Trellis 要点，并用中文重新写。
