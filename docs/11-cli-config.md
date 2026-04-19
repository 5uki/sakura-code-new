# 11. Sakura Code · CLI 与配置

本文档规定 `sakura-cli`(二进制的 argv 分派、子命令实现)和 `sakura-config`(TOML schema、profile 合并、校验、路径展开)。两者共同定义用户可见的入口和系统其余部分消费的解析后配置。

**本次修订要点**(回应 `16-review.md` §11 与 `17-review-response.md` §12):

1. **`sakura start` 默认语义定死**:native pipeline(直接跑 `PipelineEngine`),`--dispatch-compat` 是 opt-in 兼容层,不是隐式路径。
2. **Print 模式 CLI 结构修正**:`--output-format` 确实在 clap 中定义,`--verbose` 不再错误地 alias 到 `no_color`。
3. **`create-pr` 子命令增加前置条件**:仅在 phase ≥ Finish 且未进入 Review 状态时允许执行。
4. **路径展开统一**:所有配置值里的 `~`、`$VAR` 由 `sakura_config::paths::expand_path` 展开,规则在本文档 §9.6 明示。
5. **`worktree.yaml` schema 扩展**:增加 `copy_dirs`、`verify_per_phase`、`env`、`on_failure`,覆盖磁盘成本、phase 专用验证、环境变量、失败策略。
6. **运行时不变量引用**:CLI 子命令在所有改写 phase 状态的地方显式走 `PhaseStateOwner::PipelineEngineOnly`(见 00 §14.1)。
7. **单一 task.json 权威源**:CLI 读写都走 `TaskStore` API,worktree 里不复制 `task.json`,改写 `.current-task-ref` 指针(见 00 §14.2)。
8. **`.sakura/tasks/` 与 `.sakura/swarm/` 分家**:`sakura task` 只操作长任务目录(`tasks/`);`sakura swarm`(1.0 范围外,1.1)单独操作任务板。
9. **Delegated 权限集成**:CLI 在 spawn 子 agent 的路径上会带 `DelegatedScope`(见 05 §6.2 与 03 §2)。

---

## 1. 设计原则

- **单二进制**:`sakura`。不区分 `sakura-code`、`sakura-cli`——都指向同一个 ELF/Mach-O/PE。
- **子命令**:类似 `git`。`sakura plan`、`sakura start`、`sakura status` 等。
- **无子命令即 REPL**:`sakura` 启动交互式 REPL(默认使用 `sakura-tui`)。
- **Print 模式**:`-p "prompt"` 跑一轮打印到 stdout 后退出。适合脚本化。
- **SDK 模式**:`--sdk` 进入 NDJSON 协议(stdin 读请求、stdout 写事件)。
- **每个子命令都能独立调用**:即使 `sakura plan` 和 `sakura start` 紧密相关,也可以独立测试和脚本化。
- **可中止**:所有子命令接受 `SIGINT`/`SIGTERM`,并优雅退出(flush session、释放 worktree 锁)。
- **幂等**:能重复执行的命令(`sakura status`、`sakura cleanup --list`)多次执行结果一致。

**一个值得强调的反模式**:CLI 不做"智能判断默认值跳过步骤"。如果 `sakura start` 被调,就一定创建 worktree,不因为"已经存在 worktree"就跳过。这让脚本化行为可预测。用户想复用已存在的 worktree,就应该跑 `sakura resume` 或别的子命令。

## 2. 命令总览

```
sakura [FLAGS] [SUBCOMMAND] [ARGS]

不带子命令:启动 REPL。

子命令:
  plan          创建新任务,跑 plan agent
  start         启动流水线(native 模式直接跑 PipelineEngine;可加 --dispatch-compat)
  status        显示所有活跃 agent 状态
  cleanup       清理 worktree + 归档任务
  create-pr     创建 PR(仅允许 phase ≥ Finish)
  resume        恢复某个已挂起或崩溃的任务
  retry-phase   重跑某 phase(例如 check 失败后想重试)
  skip-phase    跳过某 phase(需 --force,写审计日志)
  task          任务 CRUD 子命令组
  session       session 管理(list/show/delete/search/resume/export)
  plugin        插件管理
  skill         skill 管理
  mcp           MCP server 管理
  config        查看 / 编辑配置
  bench         跑性能 benchmark
  doctor        健康检查
  claude-compat 一次性从 .claude/ 迁移到 .sakura/
  migrate-trellis 一次性从 .trellis/ 迁移到 .sakura/
  reindex       重建 SQLite FTS5 索引

全局 flag:
  -p, --print <PROMPT>        print 模式,跑一次就退出
      --output-format <FORMAT> text | json | stream-json(仅 print/sdk 模式)
      --profile <NAME>         选 profile
      --project <PATH>         指定项目 root(默认 $CWD)
      --model <MODEL_ID>       本次运行强制某个 model(覆盖 role map)
      --role <ROLE=MODEL>      本次运行强制某个 role 的 model,可多次(e.g. --role plan=anthropic/claude-opus-4-7)
      --sdk                    进入 SDK(NDJSON)模式
  -v, --verbose                打印 tracing(INFO)
      --trace                  打印 tracing(DEBUG)
      --no-color               禁用 ANSI 颜色
      --config <PATH>          加载指定配置文件
      --sandbox <MODE>         landlock | seccomp | sandbox_exec | none
      --dangerously-skip-permissions
                               进入 BypassPermissions 模式(仅限有沙盒的平台)
  -h, --help                   打印帮助
  -V, --version                打印版本
```

**关键修正**(回应审查 §12.2):`--verbose` 是**独立 flag**,不 alias 到 `--no-color`。`--output-format` 是 print/SDK 模式的 flag(不是 REPL 的),值为 `text|json|stream-json`。原文档把 `--verbose` 错写成 `no_color` 的 alias,本次修正。

## 3. REPL(无子命令)

### 3.1 基本调用

```bash
sakura                          # 启动 REPL,自动加载 .sakura/ 和(通过 compat 迁移的)配置
sakura --profile work           # 用指定 profile
sakura --project /tmp/foo       # 以 /tmp/foo 作为项目 root
sakura --model anthropic/claude-opus-4-7   # 强制本次 REPL main role 用 Opus
```

### 3.2 REPL 内的 slash 命令

REPL 内支持以下 slash 命令,它们展开为 `sakura` 子命令(见 09 §3):

```
/help           # 打印帮助
/model          # 查看/改当前 role->model 映射(运行时修改,仅影响下一 turn)
/plan           # 展开为 sakura plan(在 REPL 内不离开,启动 plan agent)
/start <task>   # 展开为 sakura start <task>(启动流水线;REPL 旁观流水线输出)
/status         # 展开为 sakura status
/cleanup        # 展开为 sakura cleanup
/resume         # 恢复 session
/export         # 导出当前 session
/memory         # 查看/编辑 ~/.sakura/memory/
/task           # 展开为 sakura task <subcommand>
/quit, /exit    # 退出
```

**设计决策**(回应审查 §17.1):REPL 内执行 `/start` 时,REPL 的 QueryEngine **不**跳出当前 session 去做 pipeline,而是 **fork** 一个独立的 `PipelineEngine`。两者之间通过 `sakura-registry` 和 `SessionEvent::PipelineUiSnapshot` 通信;REPL 成为流水线的观察者。这对应 00 §14.3 的 `AgentEmbedding::Interactive`——REPL 本身从不切换到 `PipelinePhase`。

## 4. Print 模式

```bash
sakura -p "What's in this repo?"
sakura -p "Explain auth.rs" --output-format json
sakura -p --role plan=anthropic/claude-opus-4-7 "Quick review of PR"
sakura -p "..." --model openai/gpt-5.4
cat spec.md | sakura -p "Summarize this spec" --output-format stream-json
```

**输出格式语义**:

| 格式 | 内容 | 适用场景 |
|------|------|----------|
| `text`(默认) | 仅最终 assistant 文本,无元信息 | 脚本 pipe、人眼阅读 |
| `json` | 一次输出最终 `{ messages, usage, cost, ... }` JSON 对象 | 结构化后处理 |
| `stream-json` | NDJSON 流(每行一个 `SessionEvent`) | 实时消费,适合 TUI/SDK 二次集成 |

`stream-json` 的行内事件类型与 `SessionEvent`(01 §3.6)完全一致,不做裁剪;这让 print 模式和 SDK 模式的下游解析器可以复用。

## 5. ★ 流水线子命令(核心)

### 5.1 `sakura plan`

对应 Trellis 的 `plan.py`:启动 plan agent 评估需求、创建任务目录、生成 jsonl 上下文清单。

```bash
sakura plan \
  --name user-auth \
  --type backend \
  --requirement "Add JWT authentication to /api/v1/users/*" \
  --priority P1 \
  --package backend
```

**参数**:

| 参数 | 简写 | 必需 | 默认 | 说明 |
|------|------|------|------|------|
| `--name` | `-n` | 是 | - | 任务 slug(禁止空格、特殊字符);与 `--title` 搭配时可缺省 |
| `--title` | - | 否 | 派生自 `--name` | 任务标题(支持空格和中文) |
| `--type` | `-t` | 是 | - | `backend` \| `frontend` \| `fullstack` \| `infra` \| `docs` |
| `--requirement` | `-r` | 是 | - | 需求描述(可用 `@file` 引用) |
| `--priority` | `-P` | 否 | `P2` | `P0` \| `P1` \| `P2` \| `P3` |
| `--package` | `-k` | 否 | `[packages].default_package` | monorepo 包名 |
| `--parent` | `-p` | 否 | - | 父任务 slug,建立父子关系 |
| `--base-branch` | - | 否 | 项目配置的 `base_branch` 或 `main` | PR 目标分支 |
| `--dry-run` | - | 否 | false | 只跑 plan agent,不写任何磁盘 |
| `--skip-research` | - | 否 | false | 不跑 research agent(研发者已有足够上下文) |

**流程**(`sakura-cli/src/commands/plan.rs`):

```rust
pub async fn cmd_plan(
    args: PlanArgs,
    config: Arc<Config>,
    task_store: Arc<dyn TaskStore>,
    provider_registry: Arc<ProviderRegistry>,
) -> Result<(), CliError> {
    // 1. 解析 + 校验
    let req = CreateTaskRequest::from_cli(&args, &config)?;
    let slug = Slug::new(&req.name)?;
    validate_slug_unique(task_store.as_ref(), &slug).await?;

    // 2. dry-run 出口
    if args.dry_run {
        let plan_agent = AiPlanAgent::new(provider_registry.clone(), &config);
        let verdict = plan_agent.evaluate(&req.requirement).await?;
        println!("{}", serde_json::to_string_pretty(&verdict)?);
        return Ok(());
    }

    // 3. 创建 Task(status = Planning)
    let task = task_store.create(req).await?;
    emit_event(PlanCliEvent::TaskCreated {
        task_id: task.id.clone(),
        dir: task.dir.clone(),
    });

    // 4. 调 plan agent
    let plan_agent = AiPlanAgent::new(provider_registry.clone(), &config);
    let verdict = plan_agent.evaluate(&task.description).await?;

    // 5. 若 Reject,写 REJECTED.md,更新 task.status,退出码 1
    if let RequirementVerdict::Reject { reasons, suggestions } = &verdict {
        let rejected_path = task.dir.join("REJECTED.md");
        tokio::fs::write(&rejected_path, render_rejection(reasons, suggestions)).await?;
        task_store.update(&task.id, PhaseStateOwner::PipelineEngineOnly, |t| {
            t.status = TaskStatus::Rejected;
            Ok(())
        }).await?;
        return Err(CliError::PlanRejected);
    }

    // 6. 调 research agent + 生成 jsonl
    if !args.skip_research {
        plan_agent.execute_plan(&task, verdict.accept_notes()).await?;
    }

    // 7. 更新 task.status = Planning → 保留(等 sakura start 再 InProgress)
    println!("=== Plan Complete ===");
    println!("Task Directory: {}", task.dir.display());
    println!("Next: sakura start {}", task.dir.display());
    Ok(())
}
```

**与设计文档的锚点**:
- `RequirementVerdict`:定义在 `sakura-agent::plan`,见 07 §6.2。
- `AiPlanAgent`:默认实现,provider 从 `ModelRole::Plan` 路由,见 02 §5。
- `write_json_atomic`:见 08 §10.4(fs2 lock + temp-rename)。
- `emit_event`:CLI 侧的事件 channel,供 `--output-format stream-json` 消费。

**典型输出**(默认 text 格式):

```
=== Multi-Agent Pipeline: Plan ===
Task: user-auth
Type: backend
Requirement: Add JWT authentication to /api/v1/users/*

Step 1: Creating task directory...
✓ Task directory: .sakura/tasks/02-03-user-auth

Step 2: Evaluating requirement with Plan Agent (Opus 4.7)...
✓ Accepted (confidence: 0.87)
   Scope suggestion: auth
   Files touched (est.): ~8

Step 3: Running research agent (Sonnet 4.6)...
✓ Found 8 relevant specs + 3 code files

Step 4: Writing prd.md, implement.jsonl, check.jsonl, research.jsonl, finish.jsonl...
✓ Done

=== Plan Complete ===
Task Directory: .sakura/tasks/02-03-user-auth
Files:
  - task.json (branch: feature/user-auth, scope: auth, base_branch: main)
  - prd.md
  - implement.jsonl (8 entries)
  - check.jsonl (5 entries)
  - finish.jsonl (3 entries)
  - research.jsonl (6 entries)

Next: sakura start .sakura/tasks/02-03-user-auth
```

### 5.2 `sakura start`

对应 Trellis 的 `start.py`:创建 worktree、启动流水线。**默认走 native mode——直接跑 `PipelineEngine`,不 spawn dispatch agent**(对应 00 §4.4 的决策)。

```bash
# native(默认推荐)
sakura start .sakura/tasks/02-03-user-auth

# dispatch 兼容模式(debug 用,复刻 Trellis 行为)
sakura start .sakura/tasks/02-03-user-auth --dispatch-compat

# 后台 + 不交互
sakura start .sakura/tasks/02-03-user-auth --yes --detach
```

**参数**:

| 参数 | 简写 | 必需 | 默认 | 说明 |
|------|------|------|------|------|
| `<task-dir>` | - | 是 | - | 位置参数。任务目录(相对 cwd 或绝对路径) |
| `--dispatch-compat` | - | 否 | false | 兼容模式:spawn dispatch agent(Opus)按 Trellis 风格调度 |
| `--platform` | - | 否 | auto | `sakura` \| `claude` \| `cursor`(仅 compat 模式有意义) |
| `--yes` | `-y` | 否 | false | 跳过所有交互确认 |
| `--detach` | - | 否 | false | 不保持 REPL/TUI 前台,后台跑;返回 PID |
| `--attach` | - | 否 | false | 前台显示 PipelineUiSnapshot(等价 TUI pipeline 面板) |
| `--dry-run` | - | 否 | false | 打印会创建的 worktree、会跑的 hook,但不执行 |
| `--max-ralph` | - | 否 | 配置值(5) | 覆盖 Ralph Loop 上限 |
| `--no-post-create` | - | 否 | false | 跳过 `worktree.yaml` 的 `post_create` 步骤 |

**`--dispatch-compat` 的语义**(回应审查 §8.5):

| 模式 | 谁调度 phase | 谁跑 AI 推理 | 成本影响 | 使用场景 |
|------|------------|-------------|---------|---------|
| native(默认) | `PipelineEngine`(Rust) | `PhaseRunner` 内的 `QueryEngine` | 每 phase 一次 AI 推理 | 生产、日常 |
| dispatch-compat | dispatch agent(AI) | dispatch 决定后 spawn subagent | 额外一次 dispatch AI 推理(~$0.5/任务) | debug、复刻 Trellis 观测、需要 AI 动态选 phase |

`--dispatch-compat` 是 opt-in,不是默认。文档和 `--help` 都标注为兼容层。

**流程**(`sakura-cli/src/commands/start.rs`,native 模式):

```rust
pub async fn cmd_start(
    args: StartArgs,
    config: Arc<Config>,
    task_store: Arc<dyn TaskStore>,
    worktree_mgr: Arc<dyn WorktreeManagerHandle>,
    registry: Arc<Registry>,
    pipeline_factory: Arc<dyn PipelineEngineFactory>,
) -> Result<(), CliError> {
    // 1. 定位 task(支持相对路径、绝对路径、slug)
    let task = resolve_task(&args.task_ref, task_store.as_ref()).await?;
    ensure_task_ready(&task)?;  // status == Planning、branch 已设置、jsonl 存在

    // 2. 读 worktree 配置
    let wt_cfg = WorktreeConfig::load(&config.project_root).await?;

    // 3. 创建 worktree
    let worktree = worktree_mgr.create(CreateWorktreeRequest {
        base_branch: task.base_branch.clone(),
        branch: task.branch.clone().ok_or(CliError::BranchMissing)?,
        dir_hint: wt_cfg.worktree_dir.clone(),
    }).await?;

    // 4. 复制文件 / 目录(按 strategy)
    for entry in &wt_cfg.copy {
        copy_file_secure(entry, &worktree.path).await?;
    }
    for entry in &wt_cfg.copy_dirs {
        copy_dir_with_strategy(entry, &worktree.path).await?;
    }

    // 5. 写 .sakura/.current-task-ref 指针(不复制 task.json)
    let ref_path = worktree.path.join(".sakura/.current-task-ref");
    tokio::fs::create_dir_all(ref_path.parent().unwrap()).await?;
    tokio::fs::write(&ref_path, task.dir.as_os_str().as_encoded_bytes()).await?;

    // 6. 注入 env
    let env_merged = merge_env(&config, &wt_cfg.env);

    // 7. 跑 post_create(按 on_failure.post_create 策略)
    if !args.no_post_create {
        run_hooks(
            &wt_cfg.post_create,
            &worktree.path,
            &env_merged,
            wt_cfg.on_failure.post_create,
        ).await?;
    }

    // 8. 更新 task.status = InProgress,记录 worktree_path(通过 PipelineEngine)
    task_store.update(&task.id, PhaseStateOwner::PipelineEngineOnly, |t| {
        t.status = TaskStatus::InProgress;
        t.worktree_path = Some(worktree.path.clone());
        Ok(())
    }).await?;

    // 9. 构造 PipelineEngine 并跑
    let engine = pipeline_factory.build(StartPipeline {
        task: task.clone(),
        worktree: worktree.clone(),
        config: config.clone(),
        mode: if args.dispatch_compat {
            PipelineMode::DispatchCompat
        } else {
            PipelineMode::Native
        },
        max_ralph: args.max_ralph.unwrap_or(config.pipeline.max_ralph),
    }).await?;

    registry.add(&engine.agent_entry()).await?;

    if args.detach {
        // 后台 spawn(PipelineEngine 在独立 tokio task 跑)
        tokio::spawn(async move {
            let _ = engine.run_to_completion().await;
        });
        println!("=== Agent Started (detached) ===");
        println!("  PID: {}", std::process::id());
        println!("  Worktree: {}", worktree.path.display());
        println!("  Registry: {}", registry.path().display());
        println!("  Attach:  sakura status --attach {}", task.id);
        Ok(())
    } else {
        // 前台跑,直至完成或 SIGINT
        let cancel = CancellationToken::new();
        install_signal_handler(cancel.clone());
        let result = tokio::select! {
            r = engine.run_to_completion() => r,
            _ = cancel.cancelled() => Err(PipelineError::Cancelled),
        };
        registry.remove(&engine.agent_entry().id).await?;
        result.map_err(Into::into)
    }
}
```

**单一权威源的具体执行**(00 §14.2 的 `TaskSourceOfTruth::RepoTaskDir`):

- 步骤 5 写 `.current-task-ref`(文件内容是主 repo 任务目录的绝对路径)。
- 步骤 8 的 `task_store.update` 实际改的是主 repo 的 `.sakura/tasks/<dir>/task.json`(`SakuraTaskStore` 内部的 `resolve_task_dir_from_cwd` 自动反向找,见 08 §10.4)。
- worktree 里**没有** task.json 副本;所有查询走 `get_by_id` / `get_by_dir`,由 store 做反向。
- `task.json.lock` 用 fs2 文件锁保护并发写,`temp-rename` 保证原子。

**典型输出**:

```
=== Multi-Agent Pipeline: Start ===
Task: .sakura/tasks/02-03-user-auth
Branch: feature/user-auth
Base branch (PR target): main
Mode: native  (use --dispatch-compat to enable Trellis-style dispatch agent)

Step 1: Creating worktree...
✓ Worktree: /projects/sakura-worktrees/feature/user-auth

Step 2: Copying files / directories...
✓ Copied 3 file(s): .env, .env.local, .sakura/developer.toml
✓ Linked 1 dir(s): node_modules (hardlink)

Step 3: Writing .current-task-ref pointer...
✓ /projects/sakura-worktrees/feature/user-auth/.sakura/.current-task-ref

Step 4: Running post_create hooks...
  Running: pnpm install --frozen-lockfile
✓ Ran 1 hook(s)

Step 5: Launching PipelineEngine (native mode)...
✓ PipelineEngine started
  Registry entry:  agent-id: user-auth-pipeline, pid: 12345, task_dir: .sakura/tasks/02-03-user-auth

=== Agent Started (foreground) ===
   ID:        user-auth-pipeline
   PID:       12345
   Session:   abc-123-def-456
   Worktree:  /projects/sakura-worktrees/feature/user-auth
   Task:      .sakura/tasks/02-03-user-auth
   Log:       /projects/sakura-worktrees/feature/user-auth/.agent-log

Press Ctrl-C to abort. Pipeline UI:

[1/6] research       ●●○○○○    running  2m 11s  $0.02
[2/6] plan           ○○○○○○    queued
[3/6] implement      ○○○○○○    queued
[4/6] check          ○○○○○○    queued
[5/6] finish         ○○○○○○    queued
[6/6] create-pr      ○○○○○○    queued
```

### 5.3 `sakura status`

对应 Trellis 的 `status.py`:列所有活跃 agent,含 `ObservabilitySnapshot`(00 §2.6)提供的细粒度状态。

```bash
sakura status
sakura status --json                  # JSON 输出
sakura status --task user-auth        # 某任务的详情
sakura status --watch                 # 持续刷新(默认 1 s)
sakura status --watch --interval 5s
sakura status --attach user-auth-pipeline   # 等价附加到 pipeline UI 面板(同 start --attach)
```

**参数**:

| 参数 | 说明 |
|------|------|
| `--json` | 结构化输出,适合脚本 |
| `--task <slug>` | 只显示某任务 |
| `--watch` | 使用 `notify` + `registry.watch()`(10 §11.3),事件驱动刷新;不是轮询 |
| `--interval <DUR>` | 配合 `--watch` 时,最小刷新间隔 |
| `--attach <id>` | 把 `PipelineUiSnapshot` 绘到 TTY,同 TUI pipeline 面板 |
| `--include-dead` | 也显示最近死亡的 agent(默认不显示) |
| `--dead-since <DUR>` | 与 `--include-dead` 搭配,时间窗口 |

**实现要点**(不是轮询!):

```rust
pub async fn cmd_status(
    args: StatusArgs,
    registry: Arc<Registry>,
    task_store: Arc<dyn TaskStore>,
) -> Result<(), CliError> {
    if !args.watch {
        let snap = registry.snapshot().await?;
        let view = build_status_view(snap, &task_store, &args).await?;
        print_status(view, args.json);
        return Ok(());
    }

    let mut stream = registry.watch();  // notify-based, not polling
    let interval = args.interval.unwrap_or(Duration::from_secs(1));
    let mut last_render = Instant::now();
    while let Some(snap) = stream.next().await {
        if last_render.elapsed() < interval { continue; }
        let view = build_status_view(snap, &task_store, &args).await?;
        clear_screen_and_render(view, args.json);
        last_render = Instant::now();
    }
    Ok(())
}
```

**示例输出**(text 格式):

```
=== Active Agents ===

● user-auth/implement
  Agent ID:  user-auth-pipeline
  PID:       12345
  Platform:  sakura (native PipelineEngine)
  Worktree:  /projects/sakura-worktrees/feature/user-auth
  Task:      .sakura/tasks/02-03-user-auth
  Phase:     3/6 (implement)
  Mode:      native
  Status:    running
  Current tool:    Edit (crates/auth/src/jwt.rs)
  Ralph:     iter 0/5
  Duration:  12m 34s
  Tokens:    in 12.4K, out 3.1K, total 15.5K
  Cost:      $0.34 (this phase) / $0.42 (task total)
  Last event: 2s ago

● user-profile/plan
  Agent ID:  user-profile-pipeline
  PID:       12346
  Platform:  sakura (native PipelineEngine)
  Phase:     2/6 (plan)
  Mode:      native
  Status:    running
  Current tool:    Read (.sakura/spec/backend/api/users.md)
  Ralph:     -
  Duration:  2m 15s
  Tokens:    in 4.2K, out 0.8K, total 5.0K
  Cost:      $0.12

Total: 2 agents (2 running, 0 dead)
Cost: $0.54 (active agents only)
```

`ObservabilitySnapshot` 字段的来源是 `Task.current_observability`(00 §2.6,08 §10.2),由 `PhaseRunner` 每次 tool 调用或 Ralph iteration 原子写回 task.json。

### 5.4 `sakura cleanup`

对应 Trellis 的 `cleanup.py`:清理 worktree、归档任务、释放 registry 槽。

```bash
sakura cleanup feature/user-auth            # 清理单个(按 branch 或 task slug)
sakura cleanup --task 02-03-user-auth       # 按 task 明确指定
sakura cleanup --merged                     # 清理所有已合并到 base 的 worktree
sakura cleanup --all                        # 清所有 active(需 --yes 或交互确认)
sakura cleanup --list                       # 只列不清,干跑
sakura cleanup feature/user-auth --keep-branch  # 保留分支
sakura cleanup feature/user-auth --keep-worktree # 仅归档任务,保留 worktree
```

**参数**:

| 参数 | 说明 |
|------|------|
| `<branch-or-slug>` | 位置参数;按 branch 或 slug 查找 |
| `--task <slug>` | 明确按 slug |
| `--merged` | 批量:所有已合并 |
| `--all` | 批量:所有 active |
| `--list` | 干跑,只打印会清什么 |
| `--keep-branch` | 清 worktree,保留分支 |
| `--keep-worktree` | 仅归档 task,保留 worktree |
| `--yes, -y` | 跳过确认 |
| `--force` | 清理时忽略"worktree 有未提交修改"错误 |

**流程**:

```rust
pub async fn cmd_cleanup(
    args: CleanupArgs,
    task_store: Arc<dyn TaskStore>,
    worktree_mgr: Arc<dyn WorktreeManagerHandle>,
    registry: Arc<Registry>,
) -> Result<(), CliError> {
    let targets = resolve_cleanup_targets(&args, &task_store, &worktree_mgr).await?;

    if args.list {
        for t in &targets { println!("would clean: {}", t.describe()); }
        return Ok(());
    }

    for target in targets {
        // 1. 检查是否还有 agent 活跃
        if let Some(entry) = registry.find_by_worktree(&target.worktree_path).await? {
            if entry.is_alive().await && !args.force {
                return Err(CliError::CleanupActiveAgent(entry.id));
            }
            registry.remove(&entry.id).await?;
        }

        // 2. 检查是否有未提交修改(除非 --force)
        if !args.force {
            ensure_clean_worktree(&target.worktree_path).await?;
        }

        // 3. 归档 task
        if !args.keep_worktree.unwrap_or(false) {
            if let Some(slug) = &target.task_slug {
                task_store.archive(slug).await?;
            }
        }

        // 4. 删 worktree + 分支
        worktree_mgr.remove(RemoveWorktreeRequest {
            path: target.worktree_path.clone(),
            delete_branch: !args.keep_branch,
        }).await?;

        println!("✓ cleaned: {}", target.describe());
    }
    Ok(())
}
```

### 5.5 `sakura create-pr`

对应 Trellis 的 `create_pr.py`:commit + push + 创建 PR。**增加前置条件**——仅允许在 phase ≥ Finish 时执行(回应审查 §12.3)。

```bash
sakura create-pr                                  # 基于当前 .current-task-ref
sakura create-pr --task 02-03-user-auth           # 明确指定任务
sakura create-pr --dry-run                        # 打印要做什么,不真跑
sakura create-pr --draft / --no-draft             # 强制/禁止 draft
sakura create-pr --base main                      # 覆盖 base branch
sakura create-pr --reviewer alice --reviewer bob  # 添加 reviewer
sakura create-pr --label hotfix                   # 添加 label
```

**前置条件**(审查 §12.3 的回应):

```rust
pub async fn cmd_create_pr(
    args: CreatePrArgs,
    config: Arc<Config>,
    task_store: Arc<dyn TaskStore>,
) -> Result<(), CliError> {
    // 1. 解析 task(--task 或当前 .current-task-ref)
    let task = resolve_task_for_pr(&args, task_store.as_ref()).await?;

    // 2. 前置条件检查
    match (&task.status, task.state.current_phase()) {
        (TaskStatus::Rejected, _) => {
            return Err(CliError::TaskRejected { slug: task.id });
        }
        (TaskStatus::Completed, _) | (TaskStatus::Review, _) => {
            return Err(CliError::AlreadyInReview { pr_url: task.pr_url.clone() });
        }
        (_, phase) if phase.index() < Phase::Finish.index() => {
            return Err(CliError::CreatePrTooEarly {
                current_phase: phase,
                required: "Finish (phase 5) or CreatePr (phase 6)".into(),
                hint: format!(
                    "Run `sakura resume {}` to advance or `sakura start {}` if stopped",
                    task.id, task.dir.display()
                ),
            });
        }
        _ => {}  // Finish 或 CreatePr 继续
    }

    // 3. dry-run
    if args.dry_run {
        let plan = build_pr_plan(&task, &args, &config).await?;
        println!("{}", plan.render());
        return Ok(());
    }

    // 4. 处理子模块变更(如果有,1.1 支持)
    handle_submodule_changes(&task).await?;

    // 5. git add/commit/push
    commit_and_push(&task, &args, &config).await?;

    // 6. 创建 PR(默认走 gh CLI,回落 octocrab,再回落 GitHub MCP)
    let pr = create_pr_via_any_backend(&task, &args, &config).await?;

    // 7. 更新 task.json 的 pr_url、status=Review、current_phase=CreatePr 已完成
    task_store.update(&task.id, PhaseStateOwner::PipelineEngineOnly, |t| {
        t.pr_url = Some(pr.url.clone());
        t.status = TaskStatus::Review;
        t.state.mark_completed(Phase::CreatePr);
        Ok(())
    }).await?;

    println!("✓ PR created: {}", pr.url);
    Ok(())
}
```

**设计决策**(§12.3):`create-pr` 既是流水线的 `CreatePr` phase 执行体,又是用户可独立触发的子命令。但**权限写入**统一走 `TaskStore::update(task, PhaseStateOwner::PipelineEngineOnly, ...)`——即使是用户手动触发,所有权依然指向 PipelineEngine(这就是不变量的含义:在语义层,只有 PipelineEngine 有资格写 phase;CLI 手动触发的场景被视为"向 engine 报告 CreatePr phase 完成")。

**PR 创建的三级后端**:

```rust
enum PrCreationBackend {
    GhCli,       // 优先:用户机器上的 gh CLI,最通用
    Octocrab,    // 回落:Rust octocrab 库 + GITHUB_TOKEN env
    McpGitHub,   // 最后:通过配置的 GitHub MCP server
}

async fn create_pr_via_any_backend(
    task: &Task, args: &CreatePrArgs, config: &Config,
) -> Result<PrInfo, CliError> {
    let backends = if let Some(explicit) = &args.backend {
        vec![explicit.clone()]
    } else {
        config.pr.backend_priority.clone()  // 配置里定
    };

    for backend in backends {
        match create_pr_with(backend, task, args, config).await {
            Ok(pr) => return Ok(pr),
            Err(CliError::BackendUnavailable { .. }) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(CliError::NoPrBackendAvailable)
}
```

### 5.6 `sakura resume`

恢复一个已挂起、崩溃或 `--detach` 的流水线。

```bash
sakura resume user-auth                 # 按 slug(主 repo 里的任务)
sakura resume abc-123-def               # 按 session id
sakura resume --latest                  # 最近一个
```

**流程**:找到 task 和 session id → 重新构造 `PipelineEngine` → 从上次暂停的 phase 继续。`SessionLoader`(08 §5.1)负责 replay JSONL,`PipelineEngine` 检查 `task.state.current` 决定从哪个 phase 开始(不会重跑已完成的 phase)。

### 5.7 `sakura retry-phase` / `sakura skip-phase`

```bash
sakura retry-phase --task user-auth            # 重跑当前 phase(Ralph 计数清零)
sakura retry-phase --task user-auth --phase implement --from-scratch
sakura skip-phase --task user-auth --force --note "手动改代码后跳过 check"
```

**设计决策**:`retry-phase` 是常规操作,`skip-phase` 是"逃生舱"——写 audit log、要求 `--note` 说明原因。审计可以通过 `sakura status --include-audit` 查看。

### 5.8 `sakura task`

对应 Trellis 的 `task.py`:任务 CRUD,只操作 `.sakura/tasks/`(长任务),不操作 `.sakura/swarm/`(见 07 §3.1)。

```bash
sakura task create "Add JWT auth" --slug user-auth --type backend --requirement "..."
sakura task list                       # 列 active
sakura task list-archive               # 列归档
sakura task show <slug>
sakura task set-current <slug>         # 设为当前 task(改 .current-task-ref)
sakura task clear-current              # 清除当前 task
sakura task archive <slug>
sakura task unarchive <slug>
sakura task add-context <slug> implement <file> <reason>
sakura task list-context <slug>
sakura task set-branch <slug> <branch>
sakura task set-scope <slug> <scope>
sakura task validate <slug>
sakura task init-context <slug> <dev-type>
sakura task set-parent <slug> <parent-slug>
sakura task rename <old-slug> <new-slug>   # 慎用,会破坏 .current-task-ref
```

**注**:`sakura task set-current` 等价于写 `.current-task-ref` 指针文件。Trellis 的 `.current-task` 是**相对路径**,Sakura 的 `.current-task-ref` 是**绝对路径**(以便 worktree 反向解析,见 00 §14.2)。迁移命令自动转换。

## 6. Session 子命令

```bash
sakura session list [--task <slug>]
sakura session show <id>
sakura session delete <id>
sakura session search "query" [--task <slug>]
sakura session resume <id>
sakura session export <id> --format markdown > out.md
sakura session export <id> --format json > out.json
sakura session export <id> --format html > out.html
sakura session reindex <id>              # 重建 SQLite FTS5(JSONL 是权威)
```

## 7. Plugin / Skill / MCP 子命令

```bash
sakura plugin list
sakura plugin install <source>               # git URL / marketplace id / local path
sakura plugin remove <name>
sakura plugin update [--all | <name>]
sakura plugin enable <name>
sakura plugin disable <name>
sakura plugin info <name>

sakura skill list
sakura skill show <name>
sakura skill enable <name>
sakura skill disable <name>

sakura mcp list
sakura mcp add <name> [--stdio <cmd> | --http <url> | --sse <url> | --ws <url>]
sakura mcp remove <name>
sakura mcp test <name>                       # 连接测试
```

## 8. 其他子命令

```bash
sakura config show [<key>]
sakura config set <key> <value>
sakura config edit                      # 打开 $EDITOR 编辑当前 profile
sakura config path                      # 打印配置文件路径
sakura doctor                           # 健康检查(读 provider key、测 MCP、检查权限配置)
sakura bench                            # 性能测试(冷启动、热启动、tool 吞吐等)
sakura claude-compat migrate            # 一次性迁移 .claude/
sakura claude-compat check              # 诊断:列 .claude/ 里哪些资产尚未迁移
sakura migrate-trellis                  # 一次性迁移 .trellis/
sakura reindex [<session-id>]           # 重建 SQLite FTS5
sakura bench --scenario pipeline-start  # 跑 pipeline 启动 benchmark
```

## 9. 配置 Schema

### 9.1 `~/.sakura/config.toml`(用户配置)

```toml
default_profile = "personal"

[profiles.personal]
# Provider 配置
[profiles.personal.providers.anthropic]
api_key = "$ANTHROPIC_API_KEY"
# 也可以用 keyring:
# api_key_source = { keyring = "sakura/anthropic" }

[profiles.personal.providers.openai]
api_key = "$OPENAI_API_KEY"

[profiles.personal.providers.gemini]
api_key = "$GEMINI_API_KEY"

[profiles.personal.providers.ollama]
base_url = "http://localhost:11434"

[profiles.personal.model_roles]
plan = "anthropic/claude-opus-4-7"
main = "anthropic/claude-sonnet-4-6"
implement = "anthropic/claude-sonnet-4-6"
verify = "anthropic/claude-haiku-4-5-20251001"
finish = "anthropic/claude-opus-4-7"       # ★ 与 verify 分离(02 §3.2)
research = "anthropic/claude-sonnet-4-6"
debug = "anthropic/claude-opus-4-7"
advisor = "anthropic/claude-sonnet-4-6"

[profiles.personal.permissions]
mode = "default"                            # default | plan | bypass_permissions
enforce_sandbox_for_bypass = true           # 0 §2.5 的硬约束
# rules 引用自项目配置;全局 rules 一般不写

[profiles.personal.session]
fsync_policy = "per_assistant_msg"          # per_message | per_interval_2s | per_assistant_msg
keep_days = 90
compress_archived = true

[profiles.personal.tui]
theme = "dark"                              # dark | light | auto | <custom>
panels = ["transcript", "input", "status", "pipeline"]
mouse = true
cursor_style = "bar"

[profiles.personal.pipeline]
default_max_ralph_iterations = 5
dispatch_compat = false                     # 默认 native(00 §4.4)
spec_scope = "active_task"                  # active_task | all
emit_observability = true                   # 写 Task.current_observability

[profiles.personal.pr]
backend_priority = ["gh_cli", "octocrab", "mcp_github"]
default_draft = true
auto_assign_reviewers = false

[profiles.personal.telemetry]
enabled = false
otlp_endpoint = ""                          # 未启用时留空
scrub_prompts = true
```

### 9.2 `.sakura/config.toml`(项目配置)

```toml
# 项目级别,进 git
[project]
base_branch = "main"
worktree_dir = "../sakura-worktrees"

[permissions]
mode = "default"

[[rules]]
match = { tool = "Bash", command_prefix = "pnpm " }
decision = "allow"

[[rules]]
match = { tool = "Bash", command_prefix = "git push" }
decision = "prompt"

[[rules]]
match = { tool = "Write", path_glob = ".env*" }
decision = "deny"

[[rules]]
match = { tool = "Edit", path_glob = "packages/*/src/**/*.ts" }
decision = "allow"

[pipeline]
default_max_ralph_iterations = 5
spec_scope = "active_task"                  # monorepo 里只注入当前 task 包的 spec
verify_timeout_sec = 300

[packages]
default_package = "backend"

[packages.backend]
path = "packages/backend"
spec_dirs = [".sakura/spec/backend"]

[packages.frontend]
path = "packages/frontend"
spec_dirs = [".sakura/spec/frontend"]

[claude_compat]
# 运行时不跑 .claude/hooks/,本项目确认
disable_runtime_compat_hooks = true
```

### 9.3 `.sakura/settings.local.toml`(个人本地,gitignore)

```toml
# 不进 git。覆盖项目配置的机密或本地首选项。
[developer]
name = "alice"                              # 与 .sakura/developer.toml 冗余,二选一
email = "alice@example.com"

[permissions]
mode = "bypass_permissions"                 # 本地自己项目想开 bypass(需 sandbox)
sandbox = "landlock"                        # linux
```

### 9.4 `.sakura/developer.toml`

```toml
name = "alice"
email = "alice@example.com"
role = "backend-engineer"
```

**Trellis 兼容**:Trellis 的 `.developer` 文件是 shell 的 `name=alice` 格式。`sakura migrate-trellis` 把它转换成 TOML;迁移后不再读原 shell 格式。运行时**不**读 `.developer`(`TaskStore::create` 只读 `developer.toml`)。

### 9.5 `.sakura/.current-task-ref`

单行文本,内容是主 repo 任务目录的**绝对路径**:

```
/projects/backend-monorepo/.sakura/tasks/02-03-user-auth
```

**关键变化**(相较 Trellis):

- Trellis 用 `.current-task`,内容是相对路径。
- Sakura 用 `.current-task-ref`,内容是**绝对路径**。
- 原因:worktree 里的 agent 需要反向找到主 repo 的 task.json,绝对路径让 `SakuraTaskStore::resolve_task_dir_from_cwd` 免去猜测。
- 迁移命令把旧的相对路径转换成绝对路径。

### 9.6 路径展开规则(新增,回应审查 §12.4)

**定义**(`crates/sakura-config/src/paths.rs`):

```rust
use std::path::{Path, PathBuf};
use std::env;

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("no HOME directory")]
    NoHome,
    #[error("env var {name:?} not set")]
    EnvMissing { name: String },
    #[error("invalid env var syntax: {0}")]
    InvalidSyntax(String),
}

/// 展开配置值里的路径。规则:
/// - `~` 或 `~/...` → 展开到 $HOME
/// - `$VAR` 或 `$VAR/...` → 展开环境变量(缺失则错,不静默空替换)
/// - `${VAR}` 或 `${VAR}/...` → 同上,允许 `$`{VAR}rest 形式
/// - 其他 → 原样保留(可能是绝对或相对路径)
pub fn expand_path(raw: &str) -> Result<PathBuf, PathError> {
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = dirs::home_dir().ok_or(PathError::NoHome)?;
        Ok(home.join(rest))
    } else if raw == "~" {
        dirs::home_dir().ok_or(PathError::NoHome)
    } else if raw.starts_with('$') {
        let (var_name, rest) = parse_env_ref(raw)?;
        let val = env::var(&var_name).map_err(|_| PathError::EnvMissing { name: var_name })?;
        let mut p = PathBuf::from(val);
        if !rest.is_empty() {
            p.push(rest.trim_start_matches('/'));
        }
        Ok(p)
    } else {
        Ok(PathBuf::from(raw))
    }
}

fn parse_env_ref(raw: &str) -> Result<(String, String), PathError> {
    // 支持 $VAR/...、${VAR}/...、$VAR(结尾无 /)
    let after_dollar = &raw[1..];
    if let Some(rest) = after_dollar.strip_prefix('{') {
        let end = rest.find('}').ok_or_else(|| PathError::InvalidSyntax(raw.into()))?;
        let var_name = rest[..end].to_string();
        let tail = &rest[end + 1..];
        Ok((var_name, tail.to_string()))
    } else {
        let end = after_dollar.find('/').unwrap_or(after_dollar.len());
        let var_name = after_dollar[..end].to_string();
        let tail = &after_dollar[end..];
        Ok((var_name, tail.to_string()))
    }
}
```

**谁调用它**:

- `sakura-config::ConfigLoader::load_raw` 在解析 TOML 后走一遍,对所有已知路径字段展开。
- `sakura-worktree::WorktreeConfig::load` 对 `worktree_dir`、`copy`、`copy_dirs[].path` 展开。
- `sakura-cli` 的子命令拿到 `<task-dir>` 位置参数时展开(允许用户传 `~/projects/...`)。

**禁止**:每个 caller 自己展开。统一通道保证一致性和审计。

## 10. ★ `.sakura/worktree.yaml`(扩展 Schema)

**相较原版的变化**(回应审查 §12.5):

- 新增 `copy_dirs`,带 `strategy: copy | hardlink | bind_mount`。
- 新增 `verify_per_phase`,覆盖全局 `verify`(check phase 可以有自己的验证命令)。
- 新增 `env`,环境变量模板。
- 新增 `on_failure`,每类 hook 的失败策略。
- 新增 `submodules`,可选(1.1)。

```yaml
# .sakura/worktree.yaml(示例,完整 schema)

# worktree 存放根目录(可 ~ / $VAR 展开)
worktree_dir: ../sakura-worktrees

# 每个 worktree 都复制的文件(小文件、配置、机密)
copy:
  - .env
  - .env.local
  - .sakura/developer.toml
  - .sakura/settings.local.toml

# ★ 新增:复制整个目录(大文件如 node_modules、.venv)
copy_dirs:
  - path: node_modules
    strategy: hardlink           # copy | hardlink | bind_mount(仅 linux)
    fallback: copy               # 若 hardlink 失败回落到 copy
  - path: .venv
    strategy: copy
  - path: target                 # Rust target 目录,bind_mount 省空间
    strategy: bind_mount
    fallback: skip               # bind 失败就跳过(避免误复制)

# 创建 worktree 后在 worktree 目录里跑的命令
post_create:
  - pnpm install --frozen-lockfile
  - pnpm build

# Ralph Loop 的全局验证命令(check agent 必须通过这些才能停)
verify:
  - pnpm lint
  - pnpm typecheck

# ★ 新增:某个 phase 的专用验证(覆盖 verify)
verify_per_phase:
  check:
    - pnpm test
  finish:
    - pnpm build
    - pnpm test:e2e

# ★ 新增:环境变量模板(合并到子进程 env)
env:
  NODE_ENV: development
  SAKURA_WORKTREE: "1"
  # 支持 $HOST_VAR 引用宿主变量
  USER_CACHE_DIR: "$HOME/.cache/sakura/$SAKURA_WORKTREE"

# ★ 新增:失败处理
on_failure:
  post_create: abort           # abort | warn | skip | retry_once | retry_twice
  verify: retry_twice
  copy_dirs: warn              # 复制 node_modules 失败只警告

# 可选(1.1):submodule 策略
submodules:
  strategy: init_recursive      # init | init_recursive | skip
  update_on_create: true
```

**Rust 类型**:

```rust
// crates/sakura-worktree/src/config.rs

use serde::{Serialize, Deserialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorktreeConfig {
    #[serde(default = "default_worktree_dir")]
    pub worktree_dir: PathBuf,

    #[serde(default)]
    pub copy: Vec<String>,

    #[serde(default)]
    pub copy_dirs: Vec<CopyDirEntry>,

    #[serde(default)]
    pub post_create: Vec<String>,

    #[serde(default)]
    pub verify: Vec<String>,

    #[serde(default)]
    pub verify_per_phase: BTreeMap<Phase, Vec<String>>,

    #[serde(default)]
    pub env: BTreeMap<String, String>,

    #[serde(default)]
    pub on_failure: OnFailureConfig,

    #[serde(default)]
    pub submodules: SubmoduleConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CopyDirEntry {
    pub path: String,
    pub strategy: CopyStrategy,
    #[serde(default)]
    pub fallback: Option<CopyStrategy>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CopyStrategy {
    Copy,
    Hardlink,
    /// Linux only; uses `mount --bind` or `overlayfs lowerdir`.
    BindMount,
    /// 跳过,不做任何处理
    Skip,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct OnFailureConfig {
    #[serde(default)]
    pub post_create: FailurePolicy,
    #[serde(default)]
    pub verify: FailurePolicy,
    #[serde(default)]
    pub copy_dirs: FailurePolicy,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    #[default]
    Abort,
    Warn,
    Skip,
    RetryOnce,
    RetryTwice,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct SubmoduleConfig {
    #[serde(default)]
    pub strategy: SubmoduleStrategy,
    #[serde(default)]
    pub update_on_create: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubmoduleStrategy {
    #[default]
    Init,
    InitRecursive,
    Skip,
}

fn default_worktree_dir() -> PathBuf {
    PathBuf::from("../sakura-worktrees")
}
```

**设计决策**:

- `verify_per_phase` 是 `Option<Vec<String>>` per phase:未指定时回落到全局 `verify`。
- `CopyStrategy::BindMount` 在 macOS / Windows 不支持,加载时 `fallback` 自动用;若 `fallback = None`,返回错误。
- `FailurePolicy::Abort`(默认)最严格:任何 hook 失败都终止 `sakura start`。
- `env` 支持 `$HOST_VAR` 替换(在 `sakura-worktree::config::resolve_env` 里展开),子进程只看到合并后的环境变量。

## 11. 配置优先级与合并语义

从低到高(后面覆盖前面):

1. **内置默认**(编译进二进制,定义见 `sakura-config::defaults`)。
2. **用户配置**`~/.sakura/config.toml` 的 `default_profile` 默认 profile。
3. **用户 profile**`~/.sakura/profiles/<name>.toml`(`--profile` / `SAKURA_PROFILE` 选择)。
4. **项目配置**`.sakura/config.toml`(进 git)。
5. **项目本地**`.sakura/settings.local.toml`(不进 git)。
6. **环境变量**`SAKURA_*`(kebab-to-snake 映射,如 `SAKURA_MODEL_ROLE_MAIN=anthropic/claude-sonnet-4-6` → `profiles.<active>.model_roles.main`)。
7. **CLI flag**(最终,override)。

**合并规则**:

- 标量(字符串/数字/布尔):后覆盖前。
- 表(map):**深合并**(后的 key 覆盖前的对应 key,没出现的 key 保留前值)。
- 数组:**后替换前**(不合并数组元素,除非 Rules 这种特殊情况——Rules 是**追加**,下层的规则加到上层之后)。

**测试矩阵**:

```rust
#[test]
fn merge_precedence() {
    let builtin = Config::builtin();
    let user = toml::from_str(&user_toml).unwrap();
    let project = toml::from_str(&project_toml).unwrap();
    let local = toml::from_str(&local_toml).unwrap();
    let env = collect_sakura_env_vars();
    let cli = CliOverrides { model: Some("openai/gpt-5.4".into()), ..Default::default() };

    let merged = Config::merge(&[builtin, user, project, local])
        .with_env(env)
        .with_cli_overrides(cli);

    // CLI 最高优先级
    assert_eq!(merged.model_roles[&ModelRole::Main], "openai/gpt-5.4");
}
```

## 12. 环境变量

```
SAKURA_PROFILE=work                           # 等价 --profile work
SAKURA_LOG=debug                              # tracing filter(debug/info/warn/error)
SAKURA_LOG_FORMAT=json                        # text | json
SAKURA_OTLP_ENDPOINT=http://localhost:4317    # OTLP 导出
SAKURA_TELEMETRY=1                            # 启用遥测
SAKURA_MODEL=anthropic/claude-opus-4-7        # 等价 --model
SAKURA_MODEL_ROLE_MAIN=anthropic/claude-sonnet-4-6   # 等价 --role main=anthropic/...
SAKURA_PROJECT=/path/to/project               # 等价 --project
SAKURA_EXTERNAL_SANDBOX=1                     # Windows 上允许 BypassPermissions(已有外部沙盒)
SAKURA_NO_COLOR=1                             # 等价 --no-color
SAKURA_SDK_VERSION=1                          # 强制 SDK 协议版本
NO_COLOR=1                                    # 尊重 POSIX 约定
ANTHROPIC_API_KEY=sk-ant-...
OPENAI_API_KEY=sk-...
GEMINI_API_KEY=...
GITHUB_TOKEN=ghp_...                          # 给 create-pr / octocrab 用
```

**注**:任何 `SAKURA_*` 环境变量只在进程启动时读一次,运行时修改 env 不影响已加载的配置。REPL 里 `/model` 命令直接改 `ProviderRegistry::role_routes`(02 §3.5),不经过 env。

## 13. CLI 解析(完整 clap 定义)

```rust
// crates/sakura-cli/src/cli.rs

use clap::{Parser, Subcommand, Args, ValueEnum};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "sakura", version, about = "Rust-native AI coding agent")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    // ===== Print / SDK 模式 =====
    #[arg(short, long, value_name = "PROMPT")]
    pub print: Option<String>,

    #[arg(long, value_enum, value_name = "FORMAT")]
    pub output_format: Option<OutputFormat>,    // ★ 真实存在的 flag(审查 §12.2 修正)

    #[arg(long)]
    pub sdk: bool,

    // ===== 配置 =====
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,

    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,

    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    // ===== Model override =====
    #[arg(long, value_name = "MODEL_ID")]
    pub model: Option<String>,

    #[arg(long, value_name = "ROLE=MODEL", num_args = 1..)]
    pub role: Vec<String>,                      // e.g. --role plan=anthropic/claude-opus-4-7

    // ===== Logging =====
    #[arg(short, long)]
    pub verbose: bool,                          // ★ 独立 flag(审查 §12.2 修正:不再 alias 到 no_color)

    #[arg(long)]
    pub trace: bool,

    // ===== Color / 显示 =====
    #[arg(long)]
    pub no_color: bool,

    // ===== Sandbox / 权限 =====
    #[arg(long, value_enum, value_name = "MODE")]
    pub sandbox: Option<SandboxMode>,

    #[arg(long = "dangerously-skip-permissions")]
    pub bypass_permissions: bool,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "kebab-case")]
pub enum OutputFormat {
    Text,
    Json,
    StreamJson,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum SandboxMode {
    None,
    Landlock,
    Seccomp,
    SandboxExec,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Plan(PlanArgs),
    Start(StartArgs),
    Status(StatusArgs),
    Cleanup(CleanupArgs),
    CreatePr(CreatePrArgs),
    Resume(ResumeArgs),
    RetryPhase(RetryPhaseArgs),
    SkipPhase(SkipPhaseArgs),

    #[command(subcommand)]
    Task(TaskSubcommand),
    #[command(subcommand)]
    Session(SessionSubcommand),
    #[command(subcommand)]
    Plugin(PluginSubcommand),
    #[command(subcommand)]
    Skill(SkillSubcommand),
    #[command(subcommand)]
    Mcp(McpSubcommand),
    #[command(subcommand)]
    Config(ConfigSubcommand),

    Bench(BenchArgs),
    Doctor(DoctorArgs),
    ClaudeCompat(ClaudeCompatArgs),
    MigrateTrellis(MigrateTrellisArgs),
    Reindex(ReindexArgs),
}

#[derive(Args, Debug)]
pub struct PlanArgs {
    #[arg(short, long)]
    pub name: String,

    #[arg(long)]
    pub title: Option<String>,

    #[arg(short = 't', long, value_enum)]
    pub r#type: DevType,

    #[arg(short, long)]
    pub requirement: String,

    #[arg(short = 'P', long, default_value = "p2")]
    pub priority: Priority,

    #[arg(short = 'k', long)]
    pub package: Option<String>,

    #[arg(short, long)]
    pub parent: Option<String>,

    #[arg(long)]
    pub base_branch: Option<String>,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub skip_research: bool,
}

#[derive(Args, Debug)]
pub struct StartArgs {
    /// 任务目录(相对/绝对路径)或任务 slug
    pub task_ref: String,

    #[arg(long)]
    pub dispatch_compat: bool,                  // opt-in compat 模式

    #[arg(long, default_value = "auto")]
    pub platform: String,

    #[arg(short, long)]
    pub yes: bool,

    #[arg(long)]
    pub detach: bool,

    #[arg(long)]
    pub attach: bool,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub max_ralph: Option<u32>,

    #[arg(long)]
    pub no_post_create: bool,
}

#[derive(Args, Debug)]
pub struct StatusArgs {
    #[arg(long)]
    pub json: bool,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub watch: bool,
    #[arg(long)]
    pub interval: Option<humantime::Duration>,
    #[arg(long)]
    pub attach: Option<String>,
    #[arg(long)]
    pub include_dead: bool,
    #[arg(long)]
    pub dead_since: Option<humantime::Duration>,
}

#[derive(Args, Debug)]
pub struct CleanupArgs {
    pub target: Option<String>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub merged: bool,
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub list: bool,
    #[arg(long)]
    pub keep_branch: bool,
    #[arg(long)]
    pub keep_worktree: Option<bool>,
    #[arg(short, long)]
    pub yes: bool,
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct CreatePrArgs {
    #[arg(long)]
    pub task: Option<String>,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub draft: Option<bool>,

    #[arg(long)]
    pub base: Option<String>,

    #[arg(long)]
    pub title: Option<String>,

    #[arg(long)]
    pub body: Option<String>,

    #[arg(long, value_name = "USERNAME")]
    pub reviewer: Vec<String>,

    #[arg(long)]
    pub label: Vec<String>,

    #[arg(long, value_enum)]
    pub backend: Option<PrBackend>,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum PrBackend {
    GhCli,
    Octocrab,
    McpGitHub,
}

// ... 其余 subcommand struct 类似,略 ...
```

## 14. 测试

```rust
// crates/sakura-cli/tests/cli.rs

use clap::Parser;
use sakura_cli::cli::{Cli, Command, OutputFormat};

#[test]
fn plan_args_parse() {
    let args = Cli::try_parse_from([
        "sakura", "plan",
        "--name", "user-auth",
        "--type", "backend",
        "--requirement", "Add JWT",
        "--priority", "p1",
    ]).unwrap();
    let Some(Command::Plan(p)) = args.command else { panic!("not plan") };
    assert_eq!(p.name, "user-auth");
    assert_eq!(p.r#type, DevType::Backend);
    assert_eq!(p.priority, Priority::P1);
}

#[test]
fn verbose_is_not_aliased_to_no_color() {
    // 回归测试:审查 §12.2 报告的错误
    let args = Cli::try_parse_from(["sakura", "--verbose", "-p", "hi"]).unwrap();
    assert!(args.verbose);
    assert!(!args.no_color);
}

#[test]
fn output_format_recognized() {
    let args = Cli::try_parse_from([
        "sakura", "-p", "hi", "--output-format", "stream-json",
    ]).unwrap();
    assert_eq!(args.output_format, Some(OutputFormat::StreamJson));
}

#[test]
fn start_default_is_native() {
    let args = Cli::try_parse_from([
        "sakura", "start", ".sakura/tasks/foo",
    ]).unwrap();
    let Some(Command::Start(s)) = args.command else { panic!() };
    assert!(!s.dispatch_compat);
}

#[test]
fn start_dispatch_compat_opt_in() {
    let args = Cli::try_parse_from([
        "sakura", "start", ".sakura/tasks/foo", "--dispatch-compat",
    ]).unwrap();
    let Some(Command::Start(s)) = args.command else { panic!() };
    assert!(s.dispatch_compat);
}

#[test]
fn create_pr_rejects_too_early_phase() {
    // 集成测试骨架:伪造一个 phase=Implement 的任务,期望 create-pr 返回 CreatePrTooEarly
    // ... 省略约 30 行 ...
}

#[test]
fn expand_path_home() {
    std::env::set_var("HOME", "/home/alice");
    assert_eq!(
        expand_path("~/.sakura/config.toml").unwrap(),
        PathBuf::from("/home/alice/.sakura/config.toml"),
    );
}

#[test]
fn expand_path_env_curly() {
    std::env::set_var("MY_DIR", "/data");
    assert_eq!(
        expand_path("${MY_DIR}/sub").unwrap(),
        PathBuf::from("/data/sub"),
    );
}

#[test]
fn expand_path_env_missing_errors() {
    std::env::remove_var("NONEXISTENT_XYZ_123");
    assert!(matches!(
        expand_path("$NONEXISTENT_XYZ_123/sub"),
        Err(PathError::EnvMissing { .. }),
    ));
}
```

## 15. 错误处理

CLI 侧的错误类型:

```rust
#[derive(thiserror::Error, Debug)]
pub enum CliError {
    #[error("task '{0}' not found in .sakura/tasks/")]
    TaskNotFound(String),

    #[error("task '{slug}' already rejected; see REJECTED.md")]
    TaskRejected { slug: String },

    #[error("task already in review (PR: {pr_url:?})")]
    AlreadyInReview { pr_url: Option<String> },

    #[error("create-pr not allowed: current phase is {current_phase:?}, required: {required}. Hint: {hint}")]
    CreatePrTooEarly {
        current_phase: Phase,
        required: String,
        hint: String,
    },

    #[error("plan rejected by plan agent")]
    PlanRejected,

    #[error("branch not set on task (set with: sakura task set-branch <slug> <branch>)")]
    BranchMissing,

    #[error("cannot clean active agent '{0}' without --force")]
    CleanupActiveAgent(String),

    #[error("no PR backend available (tried: gh_cli, octocrab, mcp_github)")]
    NoPrBackendAvailable,

    #[error("PR backend unavailable: {0}")]
    BackendUnavailable(String),

    #[error("pipeline error: {0}")]
    Pipeline(#[from] PipelineError),

    #[error("task store error: {0}")]
    TaskStore(#[from] TaskError),

    #[error("worktree error: {0}")]
    Worktree(#[from] WorktreeError),

    #[error("registry error: {0}")]
    Registry(#[from] RegistryError),

    #[error("config error: {0}")]
    Config(#[from] ConfigError),

    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}
```

**退出码**:

| 错误 | exit code |
|------|----------|
| `Ok(())` | 0 |
| `PlanRejected` | 1 |
| `CreatePrTooEarly` / `AlreadyInReview` | 2 |
| `TaskNotFound` / `BranchMissing` | 64(EX_USAGE) |
| `Config` | 78(EX_CONFIG) |
| `Pipeline`(流水线执行失败) | 70(EX_SOFTWARE) |
| `Io` | 74(EX_IOERR) |
| `Other` | 1 |

这些退出码和 POSIX `sysexits.h` 保持一致。脚本化调用 `sakura plan` 后可以通过 `$?` 判断拒绝还是其他错误。

## 16. CLI 子命令和架构的映射

本节回应审查 §11(CLI 入口语义),明确每个子命令触达哪个 crate:

| 子命令 | 主要入口 crate | 关键依赖 | 改 phase 状态? |
|--------|--------------|---------|--------------|
| `plan` | `sakura-cli::commands::plan` | `sakura-agent`(PlanAgent)、`sakura-task` | 是,写 `status=Planning/Rejected`,需要 `PhaseStateOwner::PipelineEngineOnly` 授权 |
| `start` | `sakura-cli::commands::start` | `sakura-pipeline`、`sakura-worktree`、`sakura-registry`、`sakura-task` | 是(通过 PipelineEngine) |
| `status` | `sakura-cli::commands::status` | `sakura-registry`(watch)、`sakura-task` | 否,只读 |
| `cleanup` | `sakura-cli::commands::cleanup` | `sakura-worktree`、`sakura-registry`、`sakura-task` | 是,`status=Archived` |
| `create-pr` | `sakura-cli::commands::create_pr` | `sakura-task`、`git2`、`gh`/`octocrab`/`sakura-mcp` | 是,`status=Review` + `pr_url` |
| `resume` | `sakura-cli::commands::resume` | `sakura-pipeline`、`sakura-session` | 是(通过 PipelineEngine 恢复) |
| `retry-phase` / `skip-phase` | `sakura-cli::commands::phase_ops` | `sakura-pipeline` | 是(通过 PipelineEngine) |
| `task <cmd>` | `sakura-cli::commands::task` | `sakura-task` | 部分:`set-current` 改 `.current-task-ref`,其他只读或创建 |
| `session *` | `sakura-cli::commands::session` | `sakura-session` | 否 |
| `plugin` / `skill` / `mcp` | `sakura-cli::commands::*` | `sakura-plugin` / `sakura-skill` / `sakura-mcp` | 否 |
| `claude-compat` / `migrate-trellis` | `sakura-cli::commands::migrate` | 多个,一次性跑 | 否(只在 `.sakura/` 下写新文件) |
| `doctor` / `bench` / `reindex` | `sakura-cli::commands::*` | 按需 | 否 |

**关键不变量**:所有改写 `task.status` 或 `task.state.current` 的路径,都必须通过 `TaskStore::update(id, PhaseStateOwner::PipelineEngineOnly, closure)`。即使是 `sakura create-pr` 手动触发,语义上仍然是"向 PipelineEngine 报告 CreatePr 完成"——权威源没变(见 00 §14.1)。

## 17. 和 REPL 的集成

REPL(无子命令模式)里的 slash 命令通过 `/` 展开为对应子命令,但**共享同一进程**(不 fork 新 sakura):

```
用户在 REPL 里输入:/start .sakura/tasks/02-03-user-auth

sakura-cli 的 SlashCommandRouter::dispatch("start", args)
  → 直接调 cmd_start(StartArgs { task_ref: "...", detach: true, attach: true, ... })
  → 返回后,REPL 的 TUI 开始显示 PipelineUiSnapshot(订阅 registry.watch())
  → REPL 的 session 保持活跃(AgentEmbedding::Interactive),用户可以继续输入
```

**关键**:REPL 的 session 不会切换 `AgentEmbedding::PipelinePhase`(那是 `PhaseRunner` 包装的 QueryEngine 专属)。REPL 是观察者 + 控制者,不是参与者。

## 18. Print 模式与 SDK 模式的差异

| 特征 | Print 模式 (`-p`) | SDK 模式 (`--sdk`) |
|------|------------------|---------------------|
| 输入 | 命令行参数 + stdin(如果是 pipe) | stdin 上的 NDJSON 请求流 |
| 输出 | stdout 上的 `OutputFormat`(text/json/stream-json) | stdout 上的 NDJSON 事件流 |
| 生命周期 | 一轮后退出 | 直到 stdin EOF |
| tools | 全部可用 | 全部可用(通过 tool_result NDJSON 帧) |
| permission prompt | stderr 问,等 y/n | NDJSON `permission_request` 事件,要求 NDJSON `permission_response` |
| 多轮会话 | 否(一次性) | 是 |
| 典型调用方 | shell 脚本、CI | VSCode 扩展、Tauri 桌面壳、编辑器 plugin |

**协议版本**:SDK 模式的 NDJSON schema 由 `sakura-sdk` 发布,加 `protocol_version: "1.0"` 字段;未来破坏性变化升级版本号,并保留前一版本 N 个月兼容层。

## 19. `sakura doctor` 的诊断输出

```
=== Sakura Doctor ===

Platform: linux x86_64 (glibc 2.39)
Sakura version: 0.1.0
Rust compiled with: 1.82

✓ config:
  ~/.sakura/config.toml ......... OK (profile=personal)
  .sakura/config.toml ........... OK
  .sakura/settings.local.toml ... OK

✓ providers:
  anthropic ..................... OK ($ANTHROPIC_API_KEY set, /v1/models 200)
  openai ........................ OK
  gemini ........................ MISSING ($GEMINI_API_KEY not set)
  ollama ........................ OK (http://localhost:11434)
  openrouter .................... NOT CONFIGURED

✓ mcp servers:
  github ........................ OK (stdio: gh mcp serve)
  linear ........................ WARNING (http: 500 on initialize, retry?)

✓ sandbox:
  available: landlock
  configured: landlock
  test spawn .................... OK

✓ permissions:
  mode: default
  rules: 14 loaded
  bypass_on_noop: DISABLED (safe)

✓ worktree:
  .sakura/worktree.yaml ......... OK
  copy_dirs strategy ............ hardlink (fallback: copy)
  verify commands ............... pnpm lint, pnpm typecheck

✓ pipeline:
  default_max_ralph_iterations ... 5
  dispatch_compat ................ false (native)

✓ invariants:
  PhaseStateOwner ............... compile-assertion passed
  TaskSourceOfTruth ............. RepoTaskDir
  AgentEmbedding ................ runtime-assertion passed

=== All checks passed ===
```

`sakura doctor` 是 self-check,不改变任何磁盘状态。CI 里可以跑作为冒烟测试。

## 20. 退出时的清理

收到 SIGINT/SIGTERM 后,CLI 入口的 shutdown 路径:

```rust
async fn cli_main() -> Result<(), CliError> {
    let cli = Cli::parse();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    install_signal_handlers(shutdown_tx.clone());

    let result = tokio::select! {
        r = dispatch(cli, shutdown_rx.clone()) => r,
        _ = shutdown_rx.changed() => {
            eprintln!("Shutting down...");
            Err(CliError::Interrupted)
        }
    };

    // Flush 所有 session writer(tokio 任务 JoinSet)
    flush_session_writers().await;

    // 释放所有 registry 锁
    release_registry_locks().await;

    // 打印退出原因
    match &result {
        Ok(_) => {},
        Err(e) => eprintln!("error: {e}"),
    }
    result
}
```

具体的信号处理:

```rust
fn install_signal_handlers(tx: tokio::sync::watch::Sender<bool>) {
    let mut sigint = tokio::signal::unix::signal(SignalKind::interrupt()).unwrap();
    let mut sigterm = tokio::signal::unix::signal(SignalKind::terminate()).unwrap();
    tokio::spawn(async move {
        tokio::select! {
            _ = sigint.recv() => {},
            _ = sigterm.recv() => {},
        }
        let _ = tx.send(true);
    });
}
```

Windows 版本用 `tokio::signal::windows::ctrl_c()` 等。

## 21. 文档位置与引用

- **上游**:`00-overview.md` §1.14(子命令清单)、§14(运行时不变量)。
- **CLI 实现**:`sakura-cli::main`(见 12 §6.3)。
- **配置消费**:每个 crate 读 `sakura-config::Config` 的 `Arc` snapshot。
- **下游**:`12-project-structure.md` 列每个 crate 的 `Cargo.toml`,包括 `sakura-cli` 的 `features = { pipeline, ... }`。

---

下一份文档(`12-project-structure.md`)规定完整 workspace 布局、每个 crate 的 Cargo.toml 模板、feature flag 矩阵、体积预算分档、crate evolution 策略。关键点是:本次修订不盲目减少 crate 数量(审查建议压到 6 个),而是用"thin re-export + 按代码量阈值拆分"的策略,在保持边界清晰的同时不制造胶水地狱。
