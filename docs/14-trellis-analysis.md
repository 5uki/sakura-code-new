# 14. Trellis 多Agent框架深度分析

> **目标读者**：Sakura Code 核心开发者，正在评估 Trellis 的模式是否应融入 Sakura 的架构。
>
> **本文结论**：Trellis 的多Agent流水线、CLI适配器、Hook驱动的上下文注入、Ralph Loop 自验证机制，以及 worktree + registry 的隔离模型，都是经过真实生产环境打磨过的宝贵模式。它们共同解决了一个 Claude Code 原生未解决的核心问题——**如何让长时间运行的 AI 编码 Agent 稳定、可恢复、可审计地完成复杂任务**。

---

## 目录

1. [什么是 Trellis，它解决什么问题](#1-什么是-trellis它解决什么问题)
2. [整体架构全景图](#2-整体架构全景图)
3. [阶段流水线 Phase Pipeline](#3-阶段流水线-phase-pipeline)
4. [多Agent启动流程（start.py / plan.py）](#4-多agent启动流程startpy--planpy)
5. [CLI 适配器模式 CLIAdapter](#5-cli-适配器模式-cliadapter)
6. [Worktree 生命周期管理](#6-worktree-生命周期管理)
7. [Agent 注册表 Registry](#7-agent-注册表-registry)
8. [任务状态与上下文传递](#8-任务状态与上下文传递)
9. [Hook 驱动的上下文注入](#9-hook-驱动的上下文注入)
10. [Ralph Loop 自验证循环](#10-ralph-loop-自验证循环)
11. [SessionStart 上下文初始化](#11-sessionstart-上下文初始化)
12. [Agent 定义与 Skill 系统](#12-agent-定义与-skill-系统)
13. [跨平台模板系统](#13-跨平台模板系统)
14. [状态监控与 StatusLine](#14-状态监控与-statusline)
15. [PR 创建与子模块处理](#15-pr-创建与子模块处理)
16. [Trellis 的设计哲学总结](#16-trellis-的设计哲学总结)
17. [Trellis 模式评估矩阵](#17-trellis-模式评估矩阵)

---

## 1. 什么是 Trellis，它解决什么问题

Trellis 是一个多AI编码平台通用的 **工作流脚手架（workflow harness）**。它本身不是一个 AI 模型，也不是一个 CLI，而是一整套围绕现有 AI 编码工具（Claude Code、Codex、Cursor、Gemini、OpenCode、iFlow、Kilo、Kiro、Antigravity、Windsurf、Qoder、CodeBuddy、Copilot、Droid 等 14+ 个平台）的 **协调层**。

### 1.1 它解决的核心痛点

原生的 AI 编码 CLI 有几个共性缺陷：

1. **单 Agent 单流程**：一个进程同时干规划、研究、实现、验证、提交全部工作，上下文污染严重，任何一个环节出错都可能拖垮整体。
2. **无任务持久化**：关闭终端后，AI 不知道昨天在干什么；即使用 `--continue`，也依赖底层 session 文件不被损坏。
3. **无结构化状态**：`todo list` 是自由文本，缺少可编程检查点——"第三阶段完成了吗？" 没有标准答案。
4. **无自验证机制**：AI 自称"代码已修复"，但 lint/typecheck 没跑；需要人工兜底。
5. **无跨平台抽象**：`claude -p xxx` 和 `codex exec xxx` 和 `gemini xxx` 参数完全不同，团队换工具就要重写所有脚本。
6. **并发不安全**：多个 Claude 实例在同一 workspace 里写同一文件，git 会崩。

Trellis 用一套**以文件系统为状态**、**以多Agent为边界**、**以 Hook 为粘合剂**的设计来正面解决这些问题。

### 1.2 灵感来源

Trellis 文档明确引用了 Anthropic 工程博客的 [Effective Harnesses for Long-Running Agents](https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents)。核心思想：

- **把长任务切成小段**，每段一个独立的 Agent，避免上下文无限膨胀。
- **把 AI 的"记忆"外化**到文件系统（`task.json`、`*.jsonl`、`prd.md`、`journal-*.md`），让任意 AI 工具都能接上继续干。
- **把 AI 的行为边界**编码到硬规则（Hook、verify 命令、completion marker）里，不依赖 AI 自觉。
- **把协作协议**（git 分支、commit 规范、PR 模板）从 AI 的 prompt 里提出来，用脚本强制执行。

### 1.3 量化规模

```
runtime 脚本（Python）： ~9246 行
  - common/：基础模块（cli_adapter, registry, worktree, paths, phase, task_* 等）
  - multi_agent/：流水线编排（start, plan, cleanup, create_pr, status_* 等）

安装时配置器（TypeScript）： ~15 个 configurator
  - 每个平台一个 configurator + 一个 template 目录

Hook 脚本：
  - inject-subagent-context.py（800行）
  - ralph-loop.py（400行）
  - session-start.py（400行）
  - statusline.py（220行）
```

对比之下，Claude Code 的整个官方工作流支持（`.claude/hooks.json`）只是一个钩子注册机制；**所有"工作流智能"都得自己写**。Trellis 就是这样一套写好的"工作流智能"，并且以 install-time 的方式无侵入地注入到你的项目里。

---

## 2. 整体架构全景图

### 2.1 目录结构

Trellis 在用户项目中创建的目录结构：

```
<project-root>/
├── .trellis/                              # Trellis 运行时根
│   ├── .developer                         # 当前开发者身份（gitignore）
│   ├── .current-task                      # 当前任务指针（gitignore）
│   ├── .ralph-state.json                  # Ralph Loop 迭代状态（gitignore）
│   ├── workflow.md                        # 工作流说明（静态）
│   ├── config.yaml                        # 项目级配置
│   ├── worktree.yaml                      # worktree 策略配置
│   ├── scripts/                           # Python runtime
│   │   ├── common/                        # 通用模块（16 个文件）
│   │   │   ├── cli_adapter.py             # CLI 抽象
│   │   │   ├── registry.py                # agent 注册表
│   │   │   ├── worktree.py                # worktree 工具
│   │   │   ├── paths.py                   # 路径规范化
│   │   │   ├── phase.py                   # 阶段追踪
│   │   │   ├── task_store.py              # 任务 CRUD
│   │   │   ├── task_utils.py              # 任务工具
│   │   │   ├── task_queue.py              # 任务队列
│   │   │   ├── task_context.py            # 任务上下文
│   │   │   ├── session_context.py         # 会话上下文
│   │   │   ├── packages_context.py        # monorepo 包上下文
│   │   │   ├── config.py                  # 配置读取
│   │   │   ├── developer.py               # 开发者身份
│   │   │   ├── git.py / git_context.py    # git 封装
│   │   │   ├── io.py / log.py             # 基础 IO
│   │   │   └── types.py                   # 类型定义
│   │   ├── multi_agent/                   # 多Agent编排
│   │   │   ├── start.py                   # 启动 dispatch agent
│   │   │   ├── plan.py                    # 启动 plan agent
│   │   │   ├── cleanup.py                 # 清理 worktree
│   │   │   ├── create_pr.py               # 创建 PR
│   │   │   ├── status.py                  # 状态汇总
│   │   │   ├── status_display.py          # 状态展示
│   │   │   └── status_monitor.py          # 实时监控
│   │   ├── hooks/
│   │   │   └── linear_sync.py             # 与 Linear 同步
│   │   ├── task.py                        # 任务 CLI 入口
│   │   ├── add_session.py                 # 追加会话记录
│   │   ├── create_bootstrap.py            # 初始化 bootstrap
│   │   ├── get_context.py                 # 获取上下文
│   │   ├── get_developer.py               # 获取当前开发者
│   │   └── init_developer.py              # 初始化开发者
│   ├── workspace/
│   │   └── <developer-name>/
│   │       ├── index.md                   # 个人索引
│   │       ├── journal-1.md               # 顺序编号日志
│   │       ├── journal-2.md
│   │       └── .agents/
│   │           └── registry.json          # agent 注册表
│   ├── tasks/                             # 任务目录
│   │   ├── 02-03-my-feature/              # <MM>-<DD>-<slug>
│   │   │   ├── task.json                  # 任务元数据
│   │   │   ├── prd.md                     # 需求文档
│   │   │   ├── info.md                    # 技术设计
│   │   │   ├── implement.jsonl            # Implement Agent 上下文
│   │   │   ├── check.jsonl                # Check Agent 上下文
│   │   │   ├── debug.jsonl                # Debug Agent 上下文
│   │   │   ├── research.jsonl             # Research Agent 上下文
│   │   │   ├── finish.jsonl               # Finish 阶段上下文
│   │   │   ├── spec.jsonl                 # 通用 spec 上下文
│   │   │   ├── .plan-log                  # plan agent 日志
│   │   │   └── REJECTED.md                # 若被拒绝则有此文件
│   │   └── archive/
│   │       └── 2026-04/
│   │           └── 01-15-old-task/
│   └── spec/                              # 开发规范
│       ├── guides/
│       ├── backend/
│       └── frontend/
│
├── .claude/                               # Claude Code 平台配置
│   ├── settings.json                      # 注册 Hook
│   ├── hooks/
│   │   ├── session-start.py
│   │   ├── inject-subagent-context.py
│   │   ├── ralph-loop.py
│   │   └── statusline.py
│   ├── agents/                            # Agent 定义（6 个）
│   │   ├── dispatch.md
│   │   ├── plan.md
│   │   ├── implement.md
│   │   ├── check.md
│   │   ├── debug.md
│   │   └── research.md
│   └── commands/trellis/                  # 13 个 Slash Command
│       ├── before-dev.md
│       ├── brainstorm.md
│       ├── break-loop.md
│       ├── check.md
│       ├── check-cross-layer.md
│       ├── create-command.md
│       ├── finish-work.md
│       ├── integrate-skill.md
│       ├── onboard.md
│       ├── parallel.md
│       ├── record-session.md
│       ├── start.md
│       └── update-spec.md
│
├── .codex/                                # Codex 平台配置（类似）
├── .cursor/                               # Cursor 平台配置
├── .gemini/                               # Gemini 平台配置
└── ...                                    # 其他 11 个平台
```

### 2.2 三层架构

```
┌─────────────────────────────────────────────────────────────────┐
│                   Layer 3: AI Agents（实际执行者）               │
│   Plan Agent · Dispatch Agent · Implement · Check · Debug ·     │
│   Research Agent                                                 │
│   （运行在 Claude/Codex/Gemini 等平台内，由 prompt 驱动）          │
└─────────────────────────────────────────────────────────────────┘
                            ▲
                            │ 调用
                            │
┌─────────────────────────────────────────────────────────────────┐
│              Layer 2: Python Runtime（流水线编排）              │
│  start.py / plan.py / cleanup.py / create_pr.py / status_*.py   │
│  task.py / add_session.py / get_context.py                      │
│  + common/ 工具模块                                              │
└─────────────────────────────────────────────────────────────────┘
                            ▲
                            │ 被 AI 调用
                            │
┌─────────────────────────────────────────────────────────────────┐
│           Layer 1: Hook & State（不可见的粘合层）                │
│  PreToolUse Hook（inject-subagent-context.py）                  │
│  SubagentStop Hook（ralph-loop.py）                             │
│  SessionStart Hook（session-start.py）                          │
│  + 文件系统状态（task.json, registry.json, *.jsonl）             │
└─────────────────────────────────────────────────────────────────┘
```

三层的分工非常清晰：
- **Layer 1**：Hook 在 AI 后面无声工作，保证状态一致、上下文充足、行为合规。
- **Layer 2**：Python 脚本负责流水线编排（启动 agent、管理 worktree、汇总状态、创建 PR），是 AI 和系统的桥梁。
- **Layer 3**：AI Agent 本身是"雇员"，只执行被分配的工作。Hook 帮他们读规范、Python 帮他们转场。

### 2.3 Trellis 的核心不变量

整个框架的正确性依赖以下不变量（invariants），每一条都有硬机制保证：

| 不变量 | 保证机制 |
|--------|---------|
| 每个任务有唯一任务目录 | `task.py create` 用 `<MM>-<DD>-<slug>` 命名，重复检测 |
| 每个 agent 有独立 worktree | `git worktree add` + `worktree.yaml` 的隔离策略 |
| current_phase 总是正确 | `inject-subagent-context.py` 每次 PreToolUse 自动推进 |
| check agent 必须通过验证才能停 | `ralph-loop.py` 在 SubagentStop 时强制检查 |
| 同一任务不会被两个 agent 同时占用 | `registry.json` 的 agent_id 唯一性 |
| 平台切换不影响工作流 | `CLIAdapter` 抽象层 |
| SessionStart 时有完整上下文 | `session-start.py` 注入 `<session-context>` |

---

## 3. 阶段流水线 Phase Pipeline

### 3.1 为什么要分阶段？

传统单 Agent 写代码的思路：

```
User: "加个登录功能"
  ↓
Claude 想一想 → 搜代码 → 写代码 → 跑测试 → 提交
```

但这样有几个问题：
- **上下文爆炸**：一个 session 要装下需求理解 + 代码调研 + 实现 + 验证 + 规范查阅，轻易超过 100K tokens。
- **错误传播**：理解错了需求，后面全错；但上下文太长，也没法中途纠正。
- **不可恢复**：session 崩了就要从头来。
- **模型选错**：规划用 Opus 的深度思考值得，但实现时反复调试更适合 Sonnet 的速度。

Trellis 的方案：**把工作切成 6 个阶段**，每阶段一个新 agent，每个 agent 只关心自己的事。

### 3.2 六阶段定义

`task.json` 里的 `next_action` 字段是权威来源：

```json
{
  "current_phase": 0,
  "next_action": [
    {"phase": 1, "action": "brainstorm"},
    {"phase": 2, "action": "research"},
    {"phase": 3, "action": "implement"},
    {"phase": 4, "action": "check"},
    {"phase": 5, "action": "update-spec"},
    {"phase": 6, "action": "record-session"}
  ]
}
```

实际多Agent流水线中还有 `finish` 和 `create-pr` 两个阶段：

| 阶段 | Agent | 职责 | 模型 | 超时 |
|------|-------|------|------|------|
| brainstorm | （人机对话） | 明确需求范围、切分子任务 | Opus | — |
| research | research agent | 搜代码找相关 spec、给出上下文清单 | Opus | — |
| plan | plan agent | 评估需求、创建 task 目录、配置 jsonl、写 prd | Opus | — |
| implement | implement agent | 按 spec 实现 feature | Opus | 30 min |
| check | check agent | 跑 lint/typecheck，自修复 | Opus | 15 min |
| debug | debug agent | 根据 codex-review 修问题 | Opus | 20 min |
| finish | check agent（with `[finish]`） | 最终验证 + 更新 spec | Opus | — |
| create-pr | `create_pr.py`（无 AI） | commit + push + gh pr create | — | — |

### 3.3 阶段转换的实现（common/phase.py）

```python
# /root/projects/sakura-reference-trellis/packages/cli/src/templates/trellis/scripts/common/phase.py

def advance_phase(task_json: Path) -> bool:
    """推进到下一阶段。"""
    data = read_json(task_json)
    if not data:
        return False

    current = data.get("current_phase", 0) or 0
    total = _total_phases(data)
    next_phase = current + 1

    if next_phase > total:
        return False  # 已经是最后阶段

    data["current_phase"] = next_phase
    return write_json(task_json, data)
```

但**真正推进阶段的不是 AI**，而是 Hook（见第 9 节）。AI 每次调用 `Task(subagent_type="implement", ...)`，PreToolUse Hook 就会：
1. 读取 `task.json` 当前 `current_phase`
2. 在 `next_action` 数组里找 `action` 匹配 `subagent_type` 的条目
3. 如果这个条目的 phase 大于当前 phase，就更新 `current_phase`

这是一种**"系统推动而非 AI 推动"** 的设计——AI 只要正确地调用子agent，阶段就会自动前进，不依赖 AI 在 prompt 里记得更新 `current_phase`。

### 3.4 并发流水线与分支流水线

Trellis 支持两种流水线拓扑：

**串行流水线**（默认）：
```
plan → implement → check → finish → create-pr
```

**分支流水线**（通过 `/trellis:parallel` 命令）：
```
               ┌→ implement-auth ─→ check → finish
plan → split →┤
               └→ implement-ui ─→ check → finish
                      ↓
                    merge PR
```

每个分支都是独立的 worktree + 独立 agent + 独立 branch，互不干扰。

---

## 4. 多Agent启动流程（start.py / plan.py）

### 4.1 Plan 阶段启动（plan.py）

Plan 阶段的入口是 `multi_agent/plan.py`，命令行签名：

```bash
python3 ./.trellis/scripts/multi_agent/plan.py \
  --name user-auth \
  --type backend \
  --requirement "Add JWT authentication to /api/v1/users/*" \
  --platform claude
```

流程：

1. **参数验证**：检查 `--type` 是 `backend | frontend | fullstack` 之一。
2. **平台识别**：根据 `--platform` 初始化 `CLIAdapter`。
3. **检查 agent 定义文件**：`adapter.get_agent_path("plan", project_root)`，确保 `.claude/agents/plan.md` 或 `.codex/agents/plan.toml` 存在。
4. **初始化开发者**：`ensure_developer(project_root)` 读 `.trellis/.developer`。
5. **创建任务目录**：调用 `task.cmd_create`，生成 `.trellis/tasks/<MM>-<DD>-<slug>/task.json`（`status: planning`，`branch: null`，`worktree_path: null`）。
6. **准备环境变量**：
   ```python
   env["PLAN_TASK_NAME"] = task_name
   env["PLAN_DEV_TYPE"] = dev_type
   env["PLAN_TASK_DIR"] = task_dir
   env["PLAN_REQUIREMENT"] = requirement
   env.pop("CLAUDECODE", None)  # 防止嵌套 session 检测
   env.update(adapter.get_non_interactive_env())
   ```
7. **构造 CLI 命令**：
   ```python
   cli_cmd = adapter.build_run_command(
       agent="plan",
       prompt=f"Start planning for task: {task_name}",
       skip_permissions=True,
       verbose=True,
       json_output=True,
   )
   ```
   例如对于 claude 平台，展开为：
   ```
   claude -p --agent plan --dangerously-skip-permissions \
     --output-format stream-json --verbose \
     "Start planning for task: user-auth"
   ```
8. **后台启动进程**：
   ```python
   popen_kwargs = {
       "stdout": log_f,
       "stderr": subprocess.STDOUT,
       "cwd": str(project_root),
       "env": env,
   }
   if sys.platform == "win32":
       popen_kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
   else:
       popen_kwargs["start_new_session"] = True

   process = subprocess.Popen(cli_cmd, **popen_kwargs)
   ```
   关键：`start_new_session=True` 让 agent 脱离父进程的 session，即使关闭终端 agent 也能继续跑。
9. **输出摘要**：打印 PID、任务目录、日志路径，让用户能 `tail -f`。

### 4.2 Dispatch 阶段启动（start.py）

Plan agent 完成后产出：

```
.trellis/tasks/02-03-user-auth/
├── task.json           # branch: feature/user-auth, dev_type: backend, scope: auth
├── prd.md              # 需求文档
├── implement.jsonl     # implement agent 上下文
├── check.jsonl         # check agent 上下文
└── debug.jsonl         # debug agent 上下文
```

此时用户运行：
```bash
python3 ./.trellis/scripts/multi_agent/start.py .trellis/tasks/02-03-user-auth
```

`start.py` 做的事（基于前面已读的 539 行源码）：

1. **前置验证**：
   - `task.json` 存在
   - 对需要 agent 定义文件的平台（claude / opencode / iflow），`.claude/agents/dispatch.md` 存在
   - `worktree.yaml` 存在
2. **读取 task.json**：
   - 如果 `status == "rejected"`，直接退出并打印 `REJECTED.md`
   - 如果 `prd.md` 不存在，说明 plan agent 没跑完，提示查 `.plan-log`
   - 读取 `branch` 字段（必填）
3. **创建 worktree**：
   ```python
   # 记录当前分支作为 PR 目标
   base_branch = run_git(["branch", "--show-current"], cwd=project_root).strip()

   # 计算 worktree 路径：<worktree_base>/<branch>
   worktree_path = worktree_base / branch

   # 创建 worktree（分支存在则 checkout，不存在则创建）
   if branch_exists:
       run_git(["worktree", "add", worktree_path, branch])
   else:
       run_git(["worktree", "add", "-b", branch, worktree_path])
   ```
4. **复制环境文件**：按 `worktree.yaml` 的 `copy` 列表把 `.env`、`.trellis/.developer` 等复制到 worktree。
5. **复制任务目录**：因为任务目录还没提交到 git，所以要手动复制到 worktree。
6. **初始化子模块**（如果是 monorepo）：
   ```python
   _init_submodules_for_task(task_data, worktree_path, project_root)
   ```
   使用 `git submodule status` 判断前缀：
   - `-` 未初始化 → 运行 `git submodule update --init`
   - ` ` 已初始化 → 跳过
   - `+` 本地有修改 → 告警跳过
   - `U` 冲突 → 告警跳过
7. **跑 post_create hooks**：按 `worktree.yaml` 的 `post_create` 列表执行（如 `pnpm install`）。
8. **在 worktree 里设置 .current-task**：
   ```python
   (worktree_workflow_dir / FILE_CURRENT_TASK).write_text(task_dir_relative)
   ```
   这样 worktree 里的 dispatch agent 进来就知道自己在干哪个任务。
9. **生成 session_id**（Claude Code 支持）：
   ```python
   if adapter.supports_session_id_on_create:
       session_id = str(uuid.uuid4()).lower()
       session_id_file.write_text(session_id)
   else:
       session_id = None  # OpenCode 从日志里提取
   ```
10. **启动 dispatch agent**：
    ```python
    cli_cmd = adapter.build_run_command(
        agent="dispatch",
        prompt="Follow your agent instructions to execute the task workflow. Start by reading .trellis/.current-task to get the task directory, then execute each action in task.json next_action array in order.",
        session_id=session_id,
        skip_permissions=True,
        verbose=True,
        json_output=True,
    )
    ```
11. **注册到 registry**：
    ```python
    registry_add_agent(
        task_id, worktree_path, agent_pid,
        task_dir_relative, project_root, platform
    )
    ```
12. **打印摘要**，包括 PID、session_id、恢复命令：
    ```
    To resume: cd /.../worktrees/feature/user-auth && claude --resume <uuid>
    ```

### 4.3 为什么这样设计？几个关键决策

#### 决策 1：两阶段启动（plan 先，dispatch 后）

**替代方案**：一条命令跑完所有阶段。

**Trellis 选择**：先跑 plan 生成 task 目录，人工检查 `prd.md` 和 jsonl 配置，确认无误后再启动 dispatch。

**理由**：
- Plan 阶段经常需要人工修正（prd 不够清晰、jsonl 漏了文件）。
- Plan 被拒绝时（`status: rejected`），不应继续做错的事。
- 人工检查点是对 AI 输出质量的第一道防线。

#### 决策 2：复制任务目录到 worktree

**替代方案**：worktree 共享主 repo 的任务目录。

**Trellis 选择**：`shutil.copytree(task_dir_abs, worktree_task_target_dir)` 把整个任务目录复制进 worktree。

**理由**：
- 任务目录（特别是 `*.jsonl` 和 `prd.md`）通常还没 commit。
- worktree 创建时分支已经切换，主 repo 的未提交文件在 worktree 里看不到。
- 复制过去后 agent 在 worktree 里可以直接 `cat .trellis/tasks/.../prd.md`。

#### 决策 3：`start_new_session=True`

**替代方案**：直接继承父进程。

**Trellis 选择**：让 agent 进程脱离 session，独立于终端。

**理由**：
- 用户关终端时 agent 还能继续干活。
- `start.py` 本身可以立即退出，不阻塞用户。
- PID 注册到 registry 后可以用 `kill $PID` 外部控制。

#### 决策 4：清理 `CLAUDECODE` 环境变量

```python
env.pop("CLAUDECODE", None)
```

**理由**：当 `start.py` 本身在 Claude Code session 内运行时（比如用户让 Claude 帮忙启动流水线），Claude Code 会设 `CLAUDECODE=1`。如果把这个变量原样传给子 Claude，新的 Claude 会检测到"嵌套 session"并拒绝启动。

这是一个非常细节但重要的工程考虑——体现了 Trellis 对真实使用场景的深刻理解。

---

## 5. CLI 适配器模式 CLIAdapter

### 5.1 为什么需要适配器？

**问题实例**：同样是"用 agent 名称 `implement`，传 prompt `Start implementation`，跑 session id `abc`"，不同平台的 CLI 命令完全不同：

| 平台 | 命令 |
|------|------|
| Claude Code | `claude -p --agent implement --session-id abc --dangerously-skip-permissions --output-format stream-json --verbose "Start implementation"` |
| OpenCode | `opencode run --agent implement --format json --log-level DEBUG --print-logs "Start implementation"` |
| Codex | `codex exec "Start implementation"` |
| iFlow | `iflow -y -p "$implement Start implementation"` |
| Gemini | `gemini "Start implementation"` |
| Qoder | `qodercli -p "Start implementation"` |

更糟的是：
- agent 命名不同：OpenCode 的 `plan` 是内置的，必须改名为 `trellis-plan`。
- session 能力不同：Claude 可以传 `--session-id` 预生成；OpenCode 只能启动后从日志提取；iFlow 只支持 `-c` 继续最近会话。
- 配置目录不同：`.claude/`、`.codex/`、`.cursor/`、`.kilocode/`、`.kiro/`、`.gemini/`、`.agent/`（Antigravity）、`.windsurf/`、`.qoder/`、`.codebuddy/`、`.github/copilot/`（Copilot）、`.factory/`（Droid）。
- agent 定义格式不同：Claude/OpenCode/iFlow 用 `.md`；Codex 用 `.toml`；Codex 的 skills 放在 `.agents/skills/<name>/SKILL.md`。

如果没有适配器，每个脚本都要写一大堆 `if platform == "claude": ... elif platform == "opencode": ...`。代码膨胀、测试困难、加新平台要改 N 处。

### 5.2 CLIAdapter 的抽象设计

`common/cli_adapter.py` 定义的 `CLIAdapter` dataclass（非常优雅）：

```python
@dataclass
class CLIAdapter:
    platform: Platform  # Literal of all supported platforms

    # 1. 名称映射（比如 OpenCode 必须用 trellis-plan）
    _AGENT_NAME_MAP: ClassVar[dict[Platform, dict[str, str]]] = {
        "claude": {},
        "opencode": {"plan": "trellis-plan"},
    }

    def get_agent_name(self, agent: str) -> str:
        mapping = self._AGENT_NAME_MAP.get(self.platform, {})
        return mapping.get(agent, agent)

    # 2. 配置目录
    @property
    def config_dir_name(self) -> str:
        if self.platform == "opencode": return ".opencode"
        elif self.platform == "cursor": return ".cursor"
        # ... 14 个平台的映射
        else: return ".claude"

    # 3. Agent 定义文件路径
    def get_agent_path(self, agent: str, project_root: Path) -> Path:
        mapped_name = self.get_agent_name(agent)
        if self.platform == "codex":
            return self.get_config_dir(project_root) / "agents" / f"{mapped_name}.toml"
        return self.get_config_dir(project_root) / "agents" / f"{mapped_name}.md"

    # 4. 命令目录路径（Cursor 用 prefix、Antigravity 用 workflows/、Copilot 用 .github/prompts/）
    def get_commands_path(self, project_root: Path, *parts: str) -> Path:
        if self.platform == "windsurf":
            # .windsurf/workflows/trellis-<name>.md
            ...
        if self.platform in ("antigravity", "kilo"):
            # .agent/workflows/<name>.md
            ...
        if self.platform == "copilot":
            # .github/prompts/<name>.prompt.md
            ...
        if self.platform == "cursor" and len(parts) >= 2 and parts[0] == "trellis":
            # .cursor/commands/trellis-<name>.md
            filename = parts[-1]
            return self.get_config_dir(project_root) / "commands" / f"trellis-{filename}"
        return self.get_config_dir(project_root) / "commands" / Path(*parts)

    # 5. 非交互环境变量
    def get_non_interactive_env(self) -> dict[str, str]:
        if self.platform == "opencode": return {"OPENCODE_NON_INTERACTIVE": "1"}
        elif self.platform == "iflow": return {"IFLOW_NON_INTERACTIVE": "1"}
        elif self.platform == "codex": return {"CODEX_NON_INTERACTIVE": "1"}
        elif self.platform == "kiro": return {"KIRO_NON_INTERACTIVE": "1"}
        # ...
        else: return {"CLAUDE_NON_INTERACTIVE": "1"}

    # 6. 构造运行命令（最关键的一个方法）
    def build_run_command(
        self,
        agent: str,
        prompt: str,
        session_id: str | None = None,
        skip_permissions: bool = True,
        verbose: bool = True,
        json_output: bool = True,
    ) -> list[str]:
        mapped_agent = self.get_agent_name(agent)

        if self.platform == "opencode":
            cmd = ["opencode", "run", "--agent", mapped_agent]
            if json_output: cmd.extend(["--format", "json"])
            if verbose: cmd.extend(["--log-level", "DEBUG", "--print-logs"])
            cmd.append(prompt)
        elif self.platform == "iflow":
            cmd = ["iflow", "-y", "-p", f"${mapped_agent} {prompt}"]
        elif self.platform == "codex":
            cmd = ["codex", "exec", prompt]
        elif self.platform == "gemini":
            cmd = ["gemini", prompt]
        elif self.platform == "qoder":
            cmd = ["qodercli", "-p", prompt]
        elif self.platform in ("antigravity", "windsurf", "codebuddy", "copilot", "droid"):
            raise ValueError(f"{self.platform} does not support CLI agent run")
        else:  # claude
            cmd = ["claude", "-p", "--agent", mapped_agent]
            if session_id: cmd.extend(["--session-id", session_id])
            if skip_permissions: cmd.append("--dangerously-skip-permissions")
            if json_output: cmd.extend(["--output-format", "stream-json"])
            if verbose: cmd.append("--verbose")
            cmd.append(prompt)

        return cmd

    # 7. 构造恢复命令
    def build_resume_command(self, session_id: str) -> list[str]:
        if self.platform == "opencode": return ["opencode", "run", "--session", session_id]
        elif self.platform == "iflow": return ["iflow", "-c"]
        elif self.platform == "codex": return ["codex", "resume", session_id]
        elif self.platform == "gemini": return ["gemini", "--resume", session_id]
        # ...
        else: return ["claude", "--resume", session_id]

    # 8. 能力属性
    @property
    def supports_cli_agents(self) -> bool:
        return self.platform in ("claude", "opencode", "iflow", "codex")

    @property
    def requires_agent_definition_file(self) -> bool:
        return self.platform in ("claude", "opencode", "iflow")

    @property
    def supports_session_id_on_create(self) -> bool:
        return self.platform == "claude"

    # 9. 平台检测（从文件系统自动识别）
    @staticmethod
    def detect_platform(project_root: Path) -> Platform:
        # 环境变量 > .opencode/ > .iflow/ > .cursor/ > .gemini/ > .codex/ ...
```

### 5.3 TypeScript 侧的 Configurator

Python 的 `CLIAdapter` 是**运行时**抽象；而 TypeScript 的 `configurator` 是**安装时**抽象。

`packages/cli/src/types/ai-tools.ts` 定义了 `AI_TOOLS` 注册表：

```typescript
export const AI_TOOLS: Record<AITool, AIToolConfig> = {
  "claude-code": {
    name: "Claude Code",
    templateDirs: ["common", "claude"],
    configDir: ".claude",
    cliFlag: "claude",
    defaultChecked: true,
    hasPythonHooks: true,
  },
  codex: {
    name: "Codex (also writes .agents/skills/)",
    templateDirs: ["common", "codex"],
    configDir: ".codex",
    supportsAgentSkills: true,  // 这个标志让 configurator 额外写 .agents/skills/
    cliFlag: "codex",
    defaultChecked: false,
    hasPythonHooks: true,
  },
  // ... 14 个平台
};
```

每个平台有一个 `src/configurators/<platform>.ts`，它的职责是：
1. 把 `templateDirs` 里对应目录的模板文件复制到用户项目。
2. 替换占位符（比如 `{{PYTHON_CMD}}` → `python3` 或 `python`）。
3. 合并 `.gitignore`。
4. 处理平台特有的配置（比如 Copilot 的 `.github/hooks/` 符号链接）。

`configurators/index.ts` 的 `PLATFORM_FUNCTIONS` 映射到每个平台的函数：
```typescript
import { configureClaudeCode } from "./claude";
import { configureCodex } from "./codex";
// ...

export const PLATFORM_FUNCTIONS: Record<AITool, ConfigureFn> = {
  "claude-code": configureClaudeCode,
  codex: configureCodex,
  // ...
};
```

### 5.4 两层抽象的分工

| 职责 | Python `CLIAdapter`（runtime） | TypeScript `configurator`（install-time） |
|------|-------------------------------|------------------------------------------|
| 构造 CLI 命令 | ✓ | ✗ |
| 启动子进程 | ✓ | ✗ |
| 读取 agent 定义位置 | ✓（运行时） | ✓（安装时写入） |
| 生成 `settings.json` | ✗ | ✓ |
| 合并 `.gitignore` | ✗ | ✓ |
| 复制模板文件 | ✗ | ✓ |
| 替换占位符 | ✗ | ✓ |
| 平台检测 | ✓（从 `.xxx/` 目录） | ✓（从 CLI flag） |

这种分层的好处：
- **安装一次，运行无数次**：configurator 只在 `trellis init` 时跑。
- **运行时零依赖 TypeScript**：用户机器上不需要 Node.js，Python 脚本就能跑。
- **配置可手动修改**：用户可以直接编辑 `.claude/settings.json`，不需要重新跑 configurator。

---

## 6. Worktree 生命周期管理

### 6.1 为什么要每个 agent 独立 worktree？

**不用 worktree 的后果**：
```
主 repo (main branch)
  ↓
agent A 改 src/auth.ts，写到磁盘
agent B 也在改 src/auth.ts，写到磁盘
  ↓
两个 AI 的修改互相覆盖，git status 乱套
```

**用 worktree 的好处**：
```
主 repo（main branch）
├── ../worktrees/feature/user-auth/     → agent A，branch feature/user-auth
├── ../worktrees/feature/user-profile/  → agent B，branch feature/user-profile
└── ../worktrees/bugfix/null-pointer/   → agent C，branch bugfix/null-pointer
```

每个 agent：
- 自己的文件系统视图（独立 checkout）
- 自己的分支（互不干扰）
- 自己的 `.current-task`（独立状态）
- 自己的 `post_create` 钩子（独立 `node_modules`）

这是真正的**隔离**，而不是靠"agent 之间互相尊重"的君子协定。

### 6.2 worktree.yaml 配置

```yaml
# .trellis/worktree.yaml
worktree_dir: ../trellis-worktrees       # worktree 根目录（相对主 repo）

copy:                                    # 创建 worktree 时复制这些文件
  - .env                                 # 环境变量（可能含密钥）
  - .env.local
  - .trellis/.developer                  # 开发者身份

post_create:                             # 创建后执行这些命令
  - pnpm install --frozen-lockfile

verify:                                  # Ralph Loop 的验证命令
  - pnpm lint
  - pnpm typecheck
```

### 6.3 worktree 创建流程（摘自 start.py）

```python
# 1. 记录当前分支（将作为 PR 目标）
base_branch = run_git(["branch", "--show-current"], cwd=project_root).strip()

# 2. 算出 worktree 路径
worktree_base = get_worktree_base_dir(project_root)  # 从 yaml 读
worktree_base.mkdir(parents=True, exist_ok=True)
worktree_path = worktree_base / branch

# 3. 创建分支 + worktree
if branch_exists:
    run_git(["worktree", "add", worktree_path, branch])
else:
    run_git(["worktree", "add", "-b", branch, worktree_path])

# 4. 复制 .env 等文件
for item in get_worktree_copy_files():
    if (project_root / item).is_file():
        shutil.copy2(project_root / item, worktree_path / item)

# 5. 复制任务目录（因为还没 commit）
shutil.copytree(task_dir_abs, worktree_path / task_dir_relative)

# 6. 初始化子模块
_init_submodules_for_task(task_data, worktree_path, project_root)

# 7. 跑 post_create 钩子
for cmd in get_worktree_post_create_hooks():
    subprocess.run(cmd, shell=True, cwd=worktree_path, check=True)

# 8. 在 worktree 里设置 .current-task
(worktree_path / ".trellis" / ".current-task").write_text(task_dir_relative)
```

### 6.4 worktree 清理（cleanup.py）

```bash
# 单个清理
python3 cleanup.py feature/user-auth

# 批量清理已合并的 worktree
python3 cleanup.py --merged

# 全部清理（危险！需要确认）
python3 cleanup.py --all
```

单个 worktree 清理流程：

```python
def cleanup_worktree(branch, repo_root, skip_confirm, keep_branch):
    # 1. 从 git worktree list 找到 worktree 路径
    worktree_path = find_worktree_by_branch(branch)

    # 2. 归档任务目录到 archive/<YYYY-MM>/
    task_dir = registry_get_task_dir(worktree_path, repo_root)
    if task_dir and is_safe_task_path(task_dir, repo_root):
        archive_task_complete(task_dir_abs, repo_root)

    # 3. 从 registry 移除
    registry_remove_by_worktree(worktree_path, repo_root)

    # 4. 删除 worktree
    run_git(["worktree", "remove", worktree_path, "--force"])

    # 5. 删除分支（可选）
    if not keep_branch:
        run_git(["branch", "-D", branch])
```

### 6.5 命名规则

Trellis 的 worktree 路径规则：
```
<worktree_dir>/<branch>
```

如果 branch 是 `feature/user-auth`，worktree 路径就是 `../trellis-worktrees/feature/user-auth`。这里有一个小技巧：路径里的 `/` 作为目录分隔符，让 worktree 也按分支层级组织。

### 6.6 与主流方案的对比

| 方案 | 隔离程度 | 并发安全 | 恢复简单度 | 盘空间 |
|------|---------|---------|-----------|--------|
| Trellis（worktree） | 完全隔离 | 安全 | 简单（切目录） | 大（每个 worktree 独立 node_modules） |
| docker | 完全隔离 | 安全 | 复杂（容器管理） | 大 + 镜像层 |
| 单 repo + lock | 共享文件 | 依赖锁 | 中等 | 小 |
| 无 | 无 | 不安全 | 不适用 | 小 |

worktree 的代价是多占一份 `node_modules`（通常几百 MB 到几 GB），但换来了**零信任**的隔离——AI 之间不可能互相破坏对方的代码。

---

## 7. Agent 注册表 Registry

### 7.1 registry.json 的结构

`/.trellis/workspace/<developer>/.agents/registry.json`：

```json
{
  "agents": [
    {
      "id": "feature-user-auth",
      "worktree_path": "/.../worktrees/feature/user-auth",
      "pid": 12345,
      "started_at": "2026-04-18T14:30:00",
      "task_dir": ".trellis/tasks/02-03-user-auth",
      "platform": "claude"
    },
    {
      "id": "feature-user-profile",
      "worktree_path": "/.../worktrees/feature/user-profile",
      "pid": 12346,
      "started_at": "2026-04-18T14:35:00",
      "task_dir": ".trellis/tasks/02-04-user-profile",
      "platform": "codex"
    }
  ]
}
```

### 7.2 registry API（common/registry.py）

```python
# 查找
registry_get_agent_by_id(agent_id, repo_root) -> dict | None
registry_get_agent_by_worktree(worktree_path, repo_root) -> dict | None
registry_search_agent(search, repo_root) -> dict | None  # ID 精确匹配或 task_dir 模糊匹配
registry_list_agents(repo_root) -> list[dict]
registry_get_task_dir(worktree_path, repo_root) -> str | None

# 修改
registry_add_agent(agent_id, worktree_path, pid, task_dir, repo_root, platform) -> bool
registry_remove_by_id(agent_id, repo_root) -> bool
registry_remove_by_worktree(worktree_path, repo_root) -> bool

# 文件访问
registry_get_file(repo_root) -> Path | None
```

### 7.3 关键细节

1. **同 ID 替换语义**：
   ```python
   # registry_add_agent 内部
   agents = [a for a in agents if a.get("id") != agent_id]  # 先移除
   agents.append(new_agent)                                  # 再加入
   ```
   如果 agent 崩溃后用户重新 start，老记录会被自动覆盖——**保持注册表干净**。

2. **为什么 registry 放在 workspace 下而不是 repo 根**？
   因为 worktree 会分享 `.git` 目录但各自有独立的工作目录。把 registry 放在 `workspace/<developer>/.agents/` 下：
   - 不同开发者（`.developer` 不同）的 registry 互不干扰。
   - 不会被 git 管理（`.trellis/workspace/` 通常在 `.gitignore`）。

3. **没有锁机制**：
   Trellis 的 registry 操作是简单的"读 → 改 → 写"，**没有文件锁**。理由：
   - 单个开发者通常不会同时 start/cleanup 多个 agent。
   - 即使竞态导致一条记录丢失，`cleanup --all` 或 `status` 可以重建。
   - 引入锁会显著复杂化跨平台实现（Windows 的 fcntl 不一样）。
   - 代价（偶尔丢条记录）< 收益（代码简单）。

4. **PID 存活检查**：Trellis 的 `status.py` 和 `status_display.py` 会用 `ps` 或 `kill -0` 检查 PID 是否还活着。僵尸进程会被标记但不自动清理（避免误删）。

---

## 8. 任务状态与上下文传递

### 8.1 task.json 结构

```json
{
  "id": "user-auth",
  "name": "user-auth",
  "title": "Add JWT authentication",
  "description": "...",
  "status": "in_progress",
  "dev_type": "backend",
  "scope": "auth",
  "package": null,
  "priority": "P1",
  "creator": "alice",
  "assignee": "alice",
  "createdAt": "2026-02-03",
  "completedAt": null,
  "branch": "feature/user-auth",
  "base_branch": "main",
  "worktree_path": "/.../worktrees/feature/user-auth",
  "current_phase": 2,
  "next_action": [
    {"phase": 1, "action": "brainstorm"},
    {"phase": 2, "action": "research"},
    {"phase": 3, "action": "implement"},
    {"phase": 4, "action": "check"},
    {"phase": 5, "action": "update-spec"},
    {"phase": 6, "action": "record-session"}
  ],
  "commit": null,
  "pr_url": null,
  "subtasks": [],
  "children": [],
  "parent": null,
  "relatedFiles": [],
  "notes": "",
  "meta": {}
}
```

关键字段：
- `status`：`planning | in_progress | review | completed | rejected`
- `current_phase`：当前所处阶段（0=未开始，1~N=对应 next_action 的 phase）
- `next_action`：阶段-动作映射（可以被 task 模板自定义）
- `parent / children`：支持父子任务（从大任务拆出子任务）
- `worktree_path`：worktree 的绝对路径（None 表示还没创建）
- `base_branch`：PR 的目标分支（通常是 main 或 develop）

### 8.2 JSONL 上下文文件

每个任务目录下有多个 `*.jsonl` 文件，每行是一个 JSON 对象：

```jsonl
// implement.jsonl
{"file": ".trellis/spec/backend/api/conventions.md", "reason": "API convention guide"}
{"file": "src/middleware/auth.ts", "reason": "Existing auth middleware pattern"}
{"file": ".trellis/spec/guides/", "type": "directory", "reason": "General guides"}
```

Hook 读这些 jsonl 时会：
1. 对 `"type": "file"` 的条目，读取单个文件内容。
2. 对 `"type": "directory"` 的条目，读取目录下所有 `.md` 文件（最多 20 个）。
3. 把读到的内容拼接成字符串，作为"上下文"注入到 agent 的 prompt。

### 8.3 为什么用 JSONL 而不是 JSON 数组？

1. **可追加写入**：`task.py add-context` 可以直接 `echo '...' >> implement.jsonl`，不需要读-改-写整个文件。
2. **容错**：单行解析失败不影响其他行。
3. **人类友好**：每行一个条目，diff 友好，review 友好。
4. **可过滤**：`grep "spec" implement.jsonl` 能快速找出所有 spec 条目。

### 8.4 上下文的层级

从最通用到最特定：

```
spec.jsonl              ← 所有 agent 都能用的基础 spec
├── implement.jsonl     ← implement agent 专用（一般扩展 spec.jsonl）
├── check.jsonl         ← check agent 专用（补充 check-cross-layer 等）
├── debug.jsonl         ← debug agent 专用（补充错误排查 spec）
├── research.jsonl      ← research agent 专用（可选）
└── finish.jsonl        ← finish 阶段专用（补充 finish-work.md）
```

Hook 的 fallback 逻辑：
```
agent-specific.jsonl 存在且非空 → 用它
否则 → fallback 到 spec.jsonl
```

这个设计允许：
- **复用**：多个 agent 共享 `spec.jsonl`。
- **特化**：某个 agent 需要额外上下文，就新建自己的 jsonl。

---

## 9. Hook 驱动的上下文注入

### 9.1 Claude Code settings.json

```json
{
  "statusLine": {
    "type": "command",
    "command": "{{PYTHON_CMD}} .claude/hooks/statusline.py"
  },
  "hooks": {
    "SessionStart": [
      {"matcher": "startup", "hooks": [{"type": "command", "command": "{{PYTHON_CMD}} .claude/hooks/session-start.py", "timeout": 10}]},
      {"matcher": "clear", "hooks": [...]},
      {"matcher": "compact", "hooks": [...]}
    ],
    "PreToolUse": [
      {"matcher": "Task", "hooks": [{"type": "command", "command": "{{PYTHON_CMD}} .claude/hooks/inject-subagent-context.py", "timeout": 30}]},
      {"matcher": "Agent", "hooks": [{"type": "command", "command": "{{PYTHON_CMD}} .claude/hooks/inject-subagent-context.py", "timeout": 30}]}
    ],
    "SubagentStop": [
      {"matcher": "check", "hooks": [{"type": "command", "command": "{{PYTHON_CMD}} .claude/hooks/ralph-loop.py", "timeout": 10}]}
    ]
  }
}
```

三类 Hook：
1. **SessionStart**：会话启动 / 清空 / 压缩时注入初始上下文。
2. **PreToolUse (Task/Agent)**：在调用子 agent 之前改写 prompt，注入完整上下文。
3. **SubagentStop (check)**：检查 check agent 是否真的通过验证，不通过则阻止停止。

### 9.2 inject-subagent-context.py 核心逻辑

```python
# /root/projects/sakura-reference-trellis/packages/cli/src/templates/claude/hooks/inject-subagent-context.py

def main():
    input_data = json.load(sys.stdin)
    tool_name = input_data.get("tool_name", "")
    if tool_name not in ("Task", "Agent"):
        sys.exit(0)

    tool_input = input_data.get("tool_input", {})
    subagent_type = tool_input.get("subagent_type", "")
    original_prompt = tool_input.get("prompt", "")
    cwd = input_data.get("cwd", os.getcwd())

    # 只处理我们关心的几种 agent
    if subagent_type not in ("implement", "check", "debug", "research"):
        sys.exit(0)

    repo_root = find_repo_root(cwd)
    if not repo_root:
        sys.exit(0)

    # 读取当前任务
    task_dir = get_current_task(repo_root)

    # implement/check/debug 需要任务目录
    if subagent_type in ("implement", "check", "debug"):
        if not task_dir:
            sys.exit(0)

        # 关键：系统级强制推进 phase
        update_current_phase(repo_root, task_dir, subagent_type)

    # 判断是否是 finish 阶段
    is_finish_phase = "[finish]" in original_prompt.lower()

    # 按 subagent 类型构造上下文和新 prompt
    if subagent_type == "implement":
        context = get_implement_context(repo_root, task_dir)
        new_prompt = build_implement_prompt(original_prompt, context)
    elif subagent_type == "check":
        if is_finish_phase:
            context = get_finish_context(repo_root, task_dir)
            new_prompt = build_finish_prompt(original_prompt, context)
        else:
            context = get_check_context(repo_root, task_dir)
            new_prompt = build_check_prompt(original_prompt, context)
    elif subagent_type == "debug":
        context = get_debug_context(repo_root, task_dir)
        new_prompt = build_debug_prompt(original_prompt, context)
    elif subagent_type == "research":
        context = get_research_context(repo_root, task_dir)
        new_prompt = build_research_prompt(original_prompt, context)

    # 返回改写后的输入
    output = {
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "updatedInput": {**tool_input, "prompt": new_prompt},
        }
    }
    print(json.dumps(output, ensure_ascii=False))
    sys.exit(0)
```

### 9.3 为什么 Hook 这么重要？

这是 Trellis 最精妙的设计之一。**Dispatch Agent 的 prompt 非常短**：
```
Task(subagent_type="implement", prompt="Implement the feature described in prd.md", ...)
```

但 Implement Agent 实际收到的 prompt（由 Hook 改写）是：
```
# Implement Agent Task

You are the Implement Agent in the Multi-Agent Pipeline.

## Your Context

=== .trellis/spec/backend/api/conventions.md ===
[full content]

=== .trellis/spec/backend/api/error-handling.md ===
[full content]

=== src/middleware/auth.ts ===
[full content]

=== .trellis/tasks/02-03-user-auth/prd.md ===
[full content]

=== .trellis/tasks/02-03-user-auth/info.md ===
[full content]

---

## Your Task

Implement the feature described in prd.md

---

## Workflow

1. Understand specs
2. Understand requirements
3. Implement feature
4. Self-check

## Important Constraints

- Do NOT execute git commit
- Follow all dev specs injected above
- Report list of modified/created files when done
```

**好处**：
- Dispatch 不需要知道哪些 spec 要读——减少上下文负担。
- Implement 拿到的所有信息都是"预筛选的"——不会到处搜 spec。
- spec 内容由 jsonl 控制——**改 jsonl 不用改 agent 定义**。
- 如果 spec 文件名变了，改一处 jsonl 即可。

### 9.4 系统级 phase 推进

最神来之笔是 `update_current_phase`：

```python
def update_current_phase(repo_root, task_dir, subagent_type):
    if subagent_type in ("debug", "research"):
        return  # 这两个 agent 不推进 phase

    task_data = read_json(task_json_path)
    current_phase = task_data.get("current_phase", 0)
    next_actions = task_data.get("next_action", [])

    action_to_agent = {
        "implement": "implement",
        "check": "check",
        "finish": "check",
    }

    new_phase = None
    for action in next_actions:
        phase_num = action.get("phase", 0)
        action_name = action.get("action", "")
        expected_agent = action_to_agent.get(action_name)
        if phase_num > current_phase and expected_agent == subagent_type:
            new_phase = phase_num
            break

    if new_phase is not None:
        task_data["current_phase"] = new_phase
        write_json(task_json_path, task_data)
```

**关键**：AI 不需要记得更新 phase。每当 AI 调用子 agent，Hook 就会自动推进阶段——这意味着**阶段状态永远准确**，哪怕 AI 自己乱跳、跳过某些阶段。

这是一种"系统兜底"的思路：不信任 AI 会老老实实更新状态，用代码强制执行。

---

## 10. Ralph Loop 自验证循环

### 10.1 "Ralph Loop" 这个名字的来源

Ralph Wiggum 是《辛普森一家》里的一个傻角色，Trellis 用这个名字来暗示一种"固执地重试直到成功"的模式。灵感是 Anthropic 工程博客提到的"让 agent 自己循环到目标达成"的技巧。

### 10.2 问题

check agent 说："lint 通过了，typecheck 通过了，测试通过了"。

但 AI 经常撒谎（hallucinate）——它可能根本没跑那些命令，只是"觉得"应该通过。传统解法是人工核对，但这违背了自动化的初衷。

### 10.3 Ralph Loop 的方案

**在 SubagentStop Hook 里拦截 check agent 的停止**：

```python
# ralph-loop.py 的主要逻辑

MAX_ITERATIONS = 5  # 最多 5 次循环

def main():
    input_data = json.load(sys.stdin)
    hook_event = input_data.get("hook_event_name", "")
    if hook_event != "SubagentStop":
        sys.exit(0)

    agent_type = input_data.get("agent_type", "")
    last_assistant_message = input_data.get("last_assistant_message", "")
    cwd = input_data.get("cwd", os.getcwd())

    # 只处理 check agent
    if agent_type != "check":
        sys.exit(0)

    repo_root = find_repo_root(cwd)
    task_dir = get_current_task(repo_root)
    if not task_dir:
        sys.exit(0)

    # 加载 / 更新 state
    state = load_state(repo_root)
    if state.get("task") != task_dir:
        state = {"task": task_dir, "iteration": 0, "started_at": datetime.now().isoformat()}
    state["iteration"] += 1
    save_state(repo_root, state)

    # 安全上限
    if state["iteration"] >= MAX_ITERATIONS:
        state["iteration"] = 0
        save_state(repo_root, state)
        print(json.dumps({"decision": "allow", "reason": "Max iterations reached."}))
        sys.exit(0)

    # 检查 verify 命令
    verify_commands = get_verify_commands(repo_root)  # 从 worktree.yaml 读
    if verify_commands:
        passed, message = run_verify_commands(repo_root, verify_commands)
        if passed:
            state["iteration"] = 0
            save_state(repo_root, state)
            print(json.dumps({"decision": "allow", "reason": "All verify commands passed."}))
        else:
            # 阻止停止，让 check agent 继续改
            print(json.dumps({
                "decision": "block",
                "reason": f"Iteration {state['iteration']}/{MAX_ITERATIONS}. Verification failed:\n{message}\n\nPlease fix the issues and try again."
            }))
    else:
        # 没配置 verify 命令，fallback 到 completion markers
        markers = get_completion_markers(repo_root, task_dir)  # 从 check.jsonl 读
        all_complete, missing = check_completion(last_assistant_message, markers)
        if all_complete:
            print(json.dumps({"decision": "allow", "reason": "All markers found."}))
        else:
            print(json.dumps({
                "decision": "block",
                "reason": f"Missing markers: {', '.join(missing)}.\n\nIMPORTANT: You must ACTUALLY run the checks, not just output the markers."
            }))
```

### 10.4 两种验证模式

**模式 1：verify 命令**（推荐）
```yaml
# worktree.yaml
verify:
  - pnpm lint
  - pnpm typecheck
  - pnpm test
```

Hook 会在 SubagentStop 时**真的执行**这些命令，用 exit code 判断通过与否。AI 无法撒谎。

**模式 2：completion markers**（fallback）
```jsonl
// check.jsonl
{"file": ".trellis/spec/backend/lint.md", "reason": "Lint rules"}
{"file": ".trellis/spec/backend/typecheck.md", "reason": "Typecheck"}
```

Hook 把每个 `reason` 转成 `{REASON_UPPER}_FINISH` marker（如 `LINT_FINISH`），要求 check agent 在输出里包含所有 marker。marker 本身不保证验证跑过，但是它强迫 AI **显式声明**每一项都做了。

### 10.5 状态文件 .ralph-state.json

```json
{
  "task": ".trellis/tasks/02-03-user-auth",
  "iteration": 2,
  "started_at": "2026-04-18T14:30:00"
}
```

- 切换到新任务时自动重置。
- 30 分钟以上的老 state 自动重置（避免 state 泄露到下次）。

### 10.6 Ralph Loop 的本质

这是一种**"AI 不能自己说自己通过"**的设计——有客观的外部验证（verify 命令），或者至少有结构化的 marker 约束。它把 AI 放到一个循环里：
```
check → 验证失败 → 回到 check → 修 → 验证 → ... → 通过 → 退出
```

最多 5 次循环（防死循环），每次都从 Hook 得到明确的反馈。

---

## 11. SessionStart 上下文初始化

### 11.1 目的

Claude Code 启动新 session 时，AI 一开始什么都不知道。Trellis 用 SessionStart Hook 在第一次 prompt 之前注入：
- 会话上下文标签：`<session-context>`
- 项目当前状态：`<current-state>`（git 状态、活跃任务、开发者等）
- 工作流指南：`<workflow>`（workflow.md 的章节索引）
- 开发规范：`<guidelines>`（spec/ 下的 index.md）
- 当前任务状态：`<task-status>`（就绪 / 等待 / 未开始）
- 就绪标记：`<ready>`

### 11.2 session-start.py 的实现

```python
def main():
    if should_skip_injection():
        sys.exit(0)

    project_dir = Path(os.environ.get("CLAUDE_PROJECT_DIR", ".")).resolve()
    trellis_dir = project_dir / ".trellis"

    is_mono, packages, scope_config, task_pkg, default_pkg = _load_trellis_config(trellis_dir)
    allowed_pkgs = _resolve_spec_scope(is_mono, packages, scope_config, task_pkg, default_pkg)

    output = StringIO()
    output.write("""<session-context>
You are starting a new session in a Trellis-managed project.
Read and follow all instructions below carefully.
</session-context>

""")

    # 遗留结构警告
    legacy_warning = _check_legacy_spec(trellis_dir, is_mono, packages)
    if legacy_warning:
        output.write(f"<migration-warning>\n{legacy_warning}\n</migration-warning>\n\n")

    # 当前状态
    output.write("<current-state>\n")
    output.write(run_script(trellis_dir / "scripts" / "get_context.py"))
    output.write("\n</current-state>\n\n")

    # 工作流 TOC（而非全文，节省 context）
    output.write("<workflow>\n")
    output.write(_build_workflow_toc(trellis_dir / "workflow.md"))
    output.write("\n</workflow>\n\n")

    # 开发规范索引
    output.write("<guidelines>\n")
    spec_dir = trellis_dir / "spec"
    if spec_dir.is_dir():
        for sub in sorted(spec_dir.iterdir()):
            # ... 读取各个 index.md
    output.write("</guidelines>\n\n")

    # 任务状态
    task_status = _get_task_status(trellis_dir)
    output.write(f"<task-status>\n{task_status}\n</task-status>\n\n")

    output.write("""<ready>
Context loaded. Do NOT re-read.
Wait for the user's first message.
</ready>""")

    result = {
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": output.getvalue(),
        }
    }
    print(json.dumps(result, ensure_ascii=False), flush=True)
```

### 11.3 scope 过滤

对于 monorepo 项目，`spec_scope` 配置可以让不同 agent 只注入自己包的 spec：

```yaml
# config.yaml
spec_scope: active_task  # 只注入当前任务对应包的 spec
# 或
spec_scope:
  - backend
  - shared
```

这避免了 monorepo 下 spec 过大的问题——如果项目有 5 个包 × 每包 10 个 spec，全量注入会爆上下文。

### 11.4 workflow TOC 而不是全文

```python
def _build_workflow_toc(workflow_path: Path) -> str:
    content = read_file(workflow_path)
    toc_lines = [
        "# Development Workflow — Section Index",
        "Full guide: .trellis/workflow.md  (read on demand)",
        "",
    ]
    for line in content.splitlines():
        if line.startswith("## "):
            toc_lines.append(line)
    toc_lines += [
        "",
        "To read a section: use the Read tool on .trellis/workflow.md",
    ]
    return "\n".join(toc_lines)
```

注入 TOC（目录）而不是全文，让 AI 知道有哪些章节，需要时再去读。这是一种"索引先行"的经济学——**用小的上下文买大的可用知识**。

---

## 12. Agent 定义与 Skill 系统

### 12.1 Claude Code Agents 目录

`.claude/agents/` 下有 6 个 Agent 定义：

| 文件 | 角色 | 模型 | 工具 |
|------|------|------|------|
| dispatch.md | 主调度员 | opus | Read, Bash, mcp__exa__* |
| plan.md | 规划+拒绝 | opus | Read, Bash, Glob, Grep, Task |
| implement.md | 实现 | opus | 全工具 |
| check.md | 检查+自修 | opus | 全工具 |
| debug.md | 修复 | opus | 全工具 |
| research.md | 调研 | opus | Read, Glob, Grep, Task, mcp__exa__* |

### 12.2 dispatch.md 的设计思想

```markdown
---
name: dispatch
description: Multi-Agent Pipeline main dispatcher. Pure dispatcher.
tools: Read, Bash, mcp__exa__web_search_exa, mcp__exa__get_code_context_exa
model: opus
---

# Dispatch Agent

You are the Dispatch Agent in the Multi-Agent Pipeline (pure dispatcher).

## Core Principles

1. You are a pure dispatcher - Only responsible for calling subagents and scripts in order
2. You don't read specs/requirements - Hook will auto-inject all context to subagents
3. You don't need resume - Hook injects complete context on each subagent call
4. You only need simple commands - Tell subagent "start working" is enough
```

**关键**：dispatch 是"纯调度员"，不读 spec，不读 requirement，不执行具体工作。所有复杂逻辑都转嫁给子 agent（通过 Task 工具调用）。

### 12.3 plan.md 的 "拒绝权"

```markdown
## Step 0: Evaluate Requirement (CRITICAL)

### Reject If:

1. Unclear or Vague
2. Incomplete Information
3. Out of Scope
4. Potentially Harmful
5. Too Large / Should Be Split

### If Rejecting:
1. Update task.json status to "rejected"
2. Write rejection reason to REJECTED.md
3. Print summary to stdout
4. Exit immediately
```

Plan Agent 有**拒绝权**——它可以对不清晰、有害、过大的需求说 No，并在 REJECTED.md 里给出改进建议。这避免了 AI 硬着头皮做烂需求的常见坑。

### 12.4 Codex 的 Skills 系统

Codex 平台的 agents/ 下只有 3 个 agent：
- `check.toml`
- `implement.toml`
- `research.toml`

它没有 dispatch agent！因为 Codex 不支持 `--agent` 参数（`codex exec` 只接收 prompt），所以调度逻辑放在 `.codex/skills/<name>/SKILL.md`（或 `.agents/skills/<name>/SKILL.md`）里。

这种跨平台的"skill vs agent"分野：
- **agent**（Claude/OpenCode/iFlow）：通过 `--agent <name>` 指定，有独立的工具权限、模型、system prompt。
- **skill**（Codex/Kiro）：通过文件自动发现（`.agents/skills/<name>/SKILL.md`），用 frontmatter 描述。

CLIAdapter 的 `get_trellis_command_path` 方法处理这种差异：
```python
def get_trellis_command_path(self, name: str) -> str:
    if self.platform == "cursor":
        return f".cursor/commands/trellis-{name}.md"
    elif self.platform == "codex":
        return f".agents/skills/{name}/SKILL.md"
    elif self.platform == "kiro":
        return f".kiro/skills/{name}/SKILL.md"
    elif self.platform == "gemini":
        return f".gemini/commands/trellis/{name}.toml"
    elif self.platform == "antigravity":
        return f".agent/workflows/{name}.md"
    # ... 14 种映射
```

### 12.5 Slash Commands

`.claude/commands/trellis/` 下的 13 个命令：

| 命令 | 用途 |
|------|------|
| `/trellis:before-dev` | 开发前检查（读 spec，确认环境） |
| `/trellis:brainstorm` | 人机对话，整理需求 |
| `/trellis:break-loop` | 出 bug 后的深度分析 |
| `/trellis:check` | 代码质量检查 |
| `/trellis:check-cross-layer` | 跨层一致性检查 |
| `/trellis:create-command` | 创建新的 slash command |
| `/trellis:finish-work` | 完工前检查清单 |
| `/trellis:integrate-skill` | 集成新 skill |
| `/trellis:onboard` | 新成员入职 |
| `/trellis:parallel` | 启动并行流水线 |
| `/trellis:record-session` | 记录本次 session |
| `/trellis:start` | 启动多agent流水线 |
| `/trellis:update-spec` | 更新开发规范 |

这些命令是**面向用户**的，dispatch agent 内部调用的是 Task 工具而不是 slash command。

---

## 13. 跨平台模板系统

### 13.1 templates/ 目录结构

```
packages/cli/src/templates/
├── trellis/              # Python runtime（所有平台共享）
│   ├── scripts/
│   ├── workflow.md
│   ├── config.yaml
│   ├── worktree.yaml
│   └── gitignore.txt
├── claude/               # Claude Code 专用
│   ├── agents/
│   ├── commands/
│   ├── hooks/
│   └── settings.json
├── codex/                # Codex 专用
│   ├── agents/*.toml
│   ├── codex-skills/
│   ├── skills/
│   ├── hooks/
│   ├── config.toml
│   └── hooks.json
├── cursor/
├── gemini/
├── opencode/
├── iflow/
├── kilo/
├── kiro/
├── antigravity/
├── windsurf/
├── qoder/
├── codebuddy/
├── copilot/
└── droid/
```

### 13.2 占位符替换

模板里常见的占位符：

| 占位符 | 替换为 |
|--------|-------|
| `{{PYTHON_CMD}}` | `python3`（Unix）或 `python`（Windows） |
| `{{PROJECT_ROOT}}` | 项目绝对路径 |
| `{{DEVELOPER_NAME}}` | 从 `.developer` 读 |

例如 `.claude/settings.json` 模板里有：
```json
"command": "{{PYTHON_CMD}} .claude/hooks/session-start.py"
```

configurator 在复制时会把 `{{PYTHON_CMD}}` 替换成真实的 Python 命令。

### 13.3 `.gitignore` 合并策略

Trellis 在用户项目里创建 `.trellis/gitignore.txt`，内容类似：
```
.trellis/.developer
.trellis/.current-task
.trellis/.ralph-state.json
.trellis/workspace/*/.agents/
```

用户的 `.gitignore` 要合并进来。configurator 的策略：
1. 读用户现有 `.gitignore`。
2. 读 trellis 的 `gitignore.txt`。
3. 用行级去重合并。
4. 在 trellis 段加 `# === Trellis ===` 注释块便于识别。

### 13.4 新增平台的流程

加一个新平台（比如 `cline`）：
1. 在 `types/ai-tools.ts` 的 `AI_TOOLS` 里加 `cline` 配置。
2. 创建 `src/configurators/cline.ts`。
3. 创建 `src/templates/cline/` 目录和模板。
4. 在 `src/configurators/index.ts` 的 `PLATFORM_FUNCTIONS` 注册。
5. 在 `src/cli/index.ts` 加 `--cline` flag。
6. 在 Python 的 `cli_adapter.py` 的 `Platform` Literal 里加 `"cline"`。
7. 在 `detect_platform` 和各个构造方法里加 cline 分支。

总共大概 20 处改动——但改完之后整个流水线（plan、start、cleanup、create_pr）都能用。

---

## 14. 状态监控与 StatusLine

### 14.1 status.py 汇总

```bash
python3 ./.trellis/scripts/multi_agent/status.py
```

输出：
```
=== Multi-Agent Pipeline Status ===

Agent: feature-user-auth (PID 12345) [claude]
  Task:     .trellis/tasks/02-03-user-auth
  Worktree: /.../worktrees/feature/user-auth
  Phase:    3/6 (implement)
  Status:   running
  Last:     Read (.trellis/spec/backend/api/conventions.md)
  Duration: 12m 34s
  Log:      /.../worktrees/feature/user-auth/.agent-log

Agent: feature-user-profile (PID 12346) [codex]
  Phase:    5/6 (check)
  Status:   waiting verify
  Ralph iteration: 2/5
  ...
```

### 14.2 status_monitor.py 实时监控

```bash
python3 ./.trellis/scripts/multi_agent/status_monitor.py --watch feature-user-auth
```

实时追踪：
- 最近一次工具调用（`Read`、`Bash`、`Write` 等）
- 最近一条 assistant 消息
- agent 是否还活着（kill -0 $PID）
- 日志增长情况

它解析 Claude Code 的 stream-json 日志格式：
```json
{"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read"}]}}
{"type": "assistant", "message": {"content": [{"type": "text", "text": "I'll read the file..."}]}}
```

也兼容 OpenCode 的格式：
```json
{"type": "tool_use", "tool": "bash", "state": {"status": "completed"}}
{"type": "text", "text": "I'll read the file..."}
```

这个多格式解析通过 `platform` 参数切换：

```python
def get_last_tool(log_file: Path, platform: str = "claude") -> str | None:
    if platform == "opencode":
        # OpenCode 格式
        if data.get("type") == "tool_use":
            return data.get("tool")
    else:
        # Claude Code 格式
        if data.get("type") == "assistant":
            for item in data.get("message", {}).get("content", []):
                if item.get("type") == "tool_use":
                    return item.get("name")
```

### 14.3 StatusLine

`.claude/hooks/statusline.py` 在 Claude Code 底部显示：

```
[P1] Add JWT authentication (in_progress)
Opus 4.7 (200K) · ctx 45% · feature/user-auth · 12m · alice · 3 task(s) · 5h 23% · 7d 12%
```

信息来源：
- 任务：`.trellis/.current-task` + `task.json`
- 开发者：`.trellis/.developer`
- 分支：`git branch --show-current`
- 模型/context/duration/rate-limits：Claude Code 通过 stdin 传入的 JSON

关键：StatusLine **从 stdin 读 Claude Code 的 session JSON**，不是从环境变量：
```python
cc_data = json.loads(sys.stdin.read())
model = cc_data.get("model", {}).get("display_name", "?")
ctx_pct = cc_data.get("context_window", {}).get("used_percentage") or 0
```

这让 Claude Code 能实时把 session 状态"推"给 status 脚本——避免 status 脚本自己去猜。

---

## 15. PR 创建与子模块处理

### 15.1 create_pr.py 流程

```bash
python3 ./.trellis/scripts/multi_agent/create_pr.py
```

流程：
1. **处理子模块变更**（如果 monorepo 里有 `git: true` 的子模块）：
   - 检测哪些子模块有未提交变更
   - 为每个子模块创建/切换到分支 `<repo-dir>/<main-branch>`
   - 提交、推送、`gh pr create`
   - 记录 `submodule_prs` 到 task.json
2. **主 repo**：
   - `git add .`（排除 `.trellis/workspace/`）
   - `git commit -m "<prefix>(<scope>): <title>"`
   - `git push -u origin <branch>`
3. **创建 Draft PR**：
   - `gh pr create --draft --base <base_branch> --title "..." --body "..."`
   - PR body 包含 task title、requirements、commits、submodule PR 链接
4. **更新 task.json**：
   - `status = "review"`
   - `pr_url = "<URL>"`
   - `current_phase = <create-pr 对应的 phase>`

### 15.2 commit message 格式

```
<prefix>(<scope>): <title>

[body]

Task: .trellis/tasks/<MM>-<DD>-<name>
Requirements: <prd.md summary>
```

- `prefix`：`feat`、`fix`、`docs`、`refactor`、`test`、`chore`
- `scope`：从 `task.json` 的 `scope` 字段读
- `title`：从 `task.json` 的 `title` 字段读

### 15.3 为什么 AI 不提交 commit？

Trellis 的原则：**只有 create_pr.py 会执行 git commit，AI agent 不能 commit**。

理由：
- commit 是重要的副作用，应该由明确的流水线步骤触发，不依赖 AI "记得"。
- AI 可能在不合适的时机 commit（比如还没跑 check）。
- commit message 的格式（包含 task 链接、requirements）需要脚本从 `task.json` 生成，AI 容易写错。
- 集中管理 commit 可以附加额外逻辑（如 linear 同步、PR 创建）。

dispatch.md 里明确写着：
```
## Important Constraints
- Do NOT execute git commit, only code modifications
```

---

## 16. Trellis 的设计哲学总结

### 16.1 核心原则

1. **用文件系统替代 AI 记忆**
   - task.json、*.jsonl、prd.md、journal-*.md 都是持久化的状态。
   - 任何 AI 工具都能读这些文件继续干活。

2. **用 Hook 替代 AI 自觉**
   - 不期望 AI 主动读 spec → Hook 自动注入。
   - 不期望 AI 主动更新 phase → Hook 自动推进。
   - 不期望 AI 诚实报告验证 → Ralph Loop 强制执行。

3. **用隔离替代信任**
   - 每个 agent 一个 worktree（文件隔离）
   - 每个 agent 一个 branch（git 隔离）
   - 每个 agent 一个 PID（进程隔离）

4. **用抽象替代重复**
   - CLIAdapter 统一 14 个平台
   - templates/ 统一 14 个配置目录
   - common/ 统一公共逻辑

5. **用阶段替代单次对话**
   - 长任务切 6 个 phase
   - 每个 phase 新 agent 新 session
   - 上下文有界，模型可换

6. **用拒绝替代强行**
   - Plan Agent 有拒绝权
   - Ralph Loop 可以阻止停止
   - 验证失败直接 exit

### 16.2 Trellis 不解决什么

- **不提供 AI 模型**：要用 Claude/Codex/Gemini/其他。
- **不提供 UI**：完全是命令行 + 文件 + Hook。
- **不提供多用户协作**：每个开发者独立 `.developer`，但没有中心服务器。
- **不提供远程执行**：所有流水线都在本地机器跑。
- **不保证成功率**：Trellis 让 AI **更可靠**，但不能让垃圾需求变成好代码。

### 16.3 Trellis 的局限

1. **Python 依赖**：所有用户机器都要装 Python 3，跨平台有坑（Windows 的 UTF-8 处理就专门写了很多 workaround）。
2. **YAML 简单解析器**：为了零依赖，自己实现了一个简单 YAML 解析器（`common/worktree.py::parse_simple_yaml`），复杂 YAML（如锚点）不支持。
3. **锁机制缺失**：registry 操作无锁，极端情况下可能丢记录。
4. **安装膨胀**：14 个平台 × 多个模板文件 = 一个 Trellis 项目会创建十几个配置目录。
5. **Hook 依赖**：如果用户自己的 Hook 和 Trellis 的 Hook 冲突，后果未定义。
6. **跨平台测试困难**：14 个平台 × Mac/Linux/Windows = 42 种组合，实际只能测其中一部分。

---

## 17. Trellis 模式评估矩阵

以下是 Trellis 的每个主要模式，是否值得 Sakura Code 借鉴的评估：

| 模式 | 值得借鉴？ | 在 Rust 里是否能做得更好？ | Sakura 已有对应物？ |
|------|----------|-----------------------|-------------------|
| **阶段流水线** | ✅ 强烈推荐 | ✅ 可以（用 enum + state machine） | ❌ 现有设计是单 session |
| **CLIAdapter 抽象** | ⚠️ 部分适用 | N/A（Sakura 只有一个 CLI） | ⚠️ `model_providers.rs` 有类似思想 |
| **Hook 驱动上下文注入** | ✅ 强烈推荐 | ✅ 可以（用 trait + 插件系统） | ⚠️ Hook 框架已有，但没这么用 |
| **Ralph Loop 自验证** | ✅ 强烈推荐 | ✅ 可以（用 subprocess + exit code） | ❌ 现有设计没有 |
| **Worktree 隔离** | ✅ 强烈推荐 | ✅ 可以（用 git2 crate） | ❌ 现有设计没有 |
| **Agent Registry** | ✅ 强烈推荐 | ✅ 可以（用 serde + fs-lock） | ❌ 现有设计没有 |
| **task.json + *.jsonl** | ✅ 强烈推荐 | ✅ 可以（serde 天然支持） | ⚠️ 现有 session 有，但不分阶段 |
| **SessionStart 上下文** | ✅ 强烈推荐 | ✅ 可以（用 handlebars 模板） | ⚠️ 有类似机制但结构不同 |
| **多平台模板系统** | ⚠️ 部分适用 | N/A（Sakura 不搞生态） | ❌ 现有设计没有 |
| **plan agent 拒绝权** | ✅ 强烈推荐 | ✅ 可以 | ❌ 现有设计没有 |
| **create_pr.py 流程** | ✅ 推荐 | ✅ 可以（用 octocrab crate） | ❌ 现有设计没有 |
| **StatusLine** | ✅ 推荐 | ✅ 可以（ratatui 原生支持） | ⚠️ TUI 有但不走 stdin 协议 |
| **子模块处理** | ⚠️ 场景特定 | ✅ 可以 | ❌ 现有设计没有 |
| **Slash Commands 层** | ✅ 推荐 | ✅ 可以 | ⚠️ 类似 skill 系统 |

**总体结论**：Trellis 的 **80% 模式** 对 Sakura Code 有直接价值。特别是：
1. **阶段流水线** + **Hook 驱动上下文注入** + **Ralph Loop** = 可以让 AI 更可靠。
2. **Worktree 隔离** + **Agent Registry** = 可以支持真正的多任务并发。
3. **task.json + *.jsonl** = 可以让 AI 跨 session 恢复工作。

但 Sakura 不需要照搬：
- **CLI Adapter**：Sakura 只有一个 CLI，不需要抽象 14 个平台。
- **模板系统**：Sakura 不需要把配置注入到别人的项目里。
- **Python 运行时**：Rust 原生就能做到 Python 的 runtime 能力。

下一份文档（`15-fusion-design.md`）会基于这个评估，设计具体的融合方案。

---

## 结语

Trellis 是一个被严重低估的工程作品。它不花哨（没有 fancy AI），不时髦（没有 agentic workflow 这种 buzzword），但它**真正解决了长任务 AI 编码的可靠性问题**。

它的智慧不在某个单点创新，而在**整体配合**：
- Worktree 给了隔离，没有隔离就没有并发。
- Registry 给了可观测，没有观测就没法调试。
- jsonl + Hook 给了可注入的上下文，没有上下文就没有稳定的子agent。
- Ralph Loop 给了自验证，没有验证就没有闭环。
- CLIAdapter 给了可移植，没有可移植就只能绑定一个平台。

把这些模式融合到 Sakura Code 的 Rust 架构里，就是下一份文档要做的事。
