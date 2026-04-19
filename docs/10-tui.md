# 10. Sakura Code · 终端 UI(TUI)

本文档规定 `sakura-tui`:基于 ratatui 的交互式 REPL。它在 session 生命周期内拥有终端设备,接收 agent 的 `SessionEvent`,产生键盘输入事件,按需重绘。

**本次修订要点**(回应审查 §11):

- **SessionEvent 定义统一到 `sakura-proto`**(§3):10 文档不再自定义 variant。
- **脏检测重绘**(§4):不再每 16ms 全量 draw,只在 state 有变化或 spinner 需 tick 时 draw。
- **Registry 事件驱动**(§12):用 `notify` 监听 registry.json 变化,不再 5s 轮询。
- **PipelineUiSnapshot 由 pipeline 层产出**(§10.1):TUI 不自己拼 phase 状态。

---

## 1. 需求

- **按需重绘**——长 transcript 空闲时 CPU 接近 0。
- **多面板**——transcript、输入、status、可选的 task 面板、可选的 pipeline 面板。
- **流式渲染**——token 来一个渲一个,不等整段。
- **可选关闭面板**——用户可以 `/panel hide pipeline` 等。
- **语法高亮**——代码块、diff 用 `syntect`。
- **主题**——明/暗、色盲友好。
- **事件驱动**——所有更新来自 `SessionEvent` 或文件系统 watcher,不用定时轮询。

## 2. 架构

```
┌────────────────────────────────────────────────────────────────────┐
│ sakura-tui::App                                                     │
│                                                                     │
│   ┌──────────────┐    ┌──────────────┐    ┌────────────────────┐ │
│   │ transcript   │    │ input        │    │ status / pipeline   │ │
│   │ (滚动)       │    │ (多行)       │    │ (固定)              │ │
│   └──────────────┘    └──────────────┘    └────────────────────┘ │
│                                                                     │
│   事件源:                                                            │
│   • SessionEvent (from agent via mpsc)                              │
│   • KeyEvent (from terminal)                                        │
│   • Tick (spinner tick only, not full redraw)                       │
│   • RegistrySnapshot (from registry file watcher)                   │
│   • TaskUpdate (from task store update broadcast)                   │
└────────────────────────────────────────────────────────────────────┘
```

## 3. 核心类型

```rust
pub struct App {
    state: AppState,
    event_rx: mpsc::Receiver<AppEvent>,
    action_tx: mpsc::Sender<AppAction>,
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

pub struct AppState {
    pub transcript: TranscriptState,
    pub input: InputState,
    pub status: StatusState,
    pub pipeline: Option<PipelineUiSnapshot>,   // 由 pipeline 层产出
    pub registry: Option<RegistrySnapshot>,      // 由 registry watcher 产出
    pub panels: PanelLayout,
    pub theme: Theme,
    pub dirty: bool,
    pub spinner_phase: u32,
}

pub enum AppEvent {
    Session(SessionEvent),            // 对应 01 §3.6 的全量 enum
    Key(KeyEvent),
    Tick,
    Resize(u16, u16),
    RegistryUpdate(RegistrySnapshot),
    TaskUpdate(Arc<Task>),
}

pub enum AppAction {
    Submit(UserPrompt),
    Abort,
    Quit,
    Scroll { delta: i32 },
    SwitchPanel(PanelKind),
    ResizePanels(PanelLayout),
}

impl AppState {
    pub fn apply_session_event(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::TextDelta { message_id, delta } => {
                self.transcript.append_assistant_text(*message_id, delta);
                self.dirty = true;
            }
            SessionEvent::ToolUseStart { tool_use_id, tool_name, args } => {
                self.transcript.start_tool_call(*tool_use_id, tool_name.clone(), args.clone());
                self.dirty = true;
            }
            SessionEvent::ToolUseEnd { tool_use_id } => {
                self.transcript.finish_tool_call(*tool_use_id);
                self.dirty = true;
            }
            SessionEvent::PhaseStarted { phase, role, index, total } => {
                self.transcript.insert_phase_break(*phase, *role, *index, *total);
                self.dirty = true;
            }
            SessionEvent::PipelineUiSnapshot(snap) => {
                self.pipeline = Some(snap.as_ref().clone());
                self.dirty = true;
            }
            SessionEvent::RegistryUiSnapshot(snap) => {
                self.registry = Some(snap.as_ref().clone());
                self.dirty = true;
            }
            // ... 其他事件
            _ => { self.dirty = true; }
        }
    }

    /// 脏检测:调用后重置 flag。
    pub fn consume_dirty(&mut self) -> bool {
        if self.dirty {
            self.dirty = false;
            true
        } else {
            false
        }
    }
}
```

## 4. 渲染循环(脏检测)

```rust
impl App {
    pub async fn run(&mut self) -> Result<(), AppError> {
        loop {
            // 只有 dirty 或 spinner 需要 tick 才 draw
            let spinner_needs_tick = self.state.spinner_active() && self.spinner_tick_due();
            if self.state.consume_dirty() || spinner_needs_tick {
                self.draw()?;
            }

            tokio::select! {
                maybe_event = self.event_rx.recv() => {
                    let Some(event) = maybe_event else { break; };
                    if !self.handle_event(event).await? {
                        break;
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(50)) => {
                    // 慢 tick,只为 spinner 服务
                    if self.state.spinner_active() {
                        self.state.spinner_phase += 1;
                    }
                }
            }
        }
        Ok(())
    }

    fn draw(&mut self) -> Result<(), AppError> {
        self.terminal.draw(|f| {
            let layout = self.layout(f.size());
            self.render_transcript(f, layout[0]);
            self.render_input(f, layout[1]);
            self.render_status(f, layout[2]);
            if let Some(pipeline_rect) = layout.get(3) {
                self.render_pipeline(f, *pipeline_rect);
            }
        })?;
        Ok(())
    }
}
```

**性能收益**:之前每 16ms 全量 draw;现在只在有事件时 draw。空闲时 CPU 接近 0。

## 5. Transcript 面板

```rust
pub struct TranscriptState {
    pub items: Vec<TranscriptItem>,
    pub scroll_offset: usize,
    pub selected: Option<usize>,
}

pub enum TranscriptItem {
    UserMessage { text: String, timestamp: DateTime<Utc> },
    AssistantMessage { text: String, thinking: Option<String>, tool_uses: Vec<ToolUseRef> },
    ToolCall { tool_name: String, args: String, result: Option<ToolResult>, status: ToolStatus },
    SystemNotice { kind: SystemKind, text: String },
    PhaseBreak { phase: Phase, role: AgentRole, index: u32, total: u32 },
}

impl App {
    fn render_transcript(&self, f: &mut Frame, rect: Rect) {
        let visible = self.state.transcript.visible_window(rect.height as usize);
        for (i, item) in visible.iter().enumerate() {
            match item {
                TranscriptItem::UserMessage { text, .. } => {
                    let p = render_user_msg(text, &self.state.theme);
                    f.render_widget(p, item_rect_at(rect, i));
                }
                TranscriptItem::AssistantMessage { text, tool_uses, .. } => {
                    let p = render_assistant_msg(text, tool_uses, &self.state.theme);
                    f.render_widget(p, item_rect_at(rect, i));
                }
                TranscriptItem::ToolCall { tool_name, args, result, status } => {
                    let p = render_tool_call(tool_name, args, result.as_ref(), *status, &self.state.theme);
                    f.render_widget(p, item_rect_at(rect, i));
                }
                TranscriptItem::PhaseBreak { phase, role, index, total } => {
                    let p = render_phase_break(*phase, *role, *index, *total, &self.state.theme);
                    f.render_widget(p, item_rect_at(rect, i));
                }
                TranscriptItem::SystemNotice { kind, text } => {
                    let p = render_system_notice(*kind, text, &self.state.theme);
                    f.render_widget(p, item_rect_at(rect, i));
                }
            }
        }
    }
}
```

### 5.1 语法高亮

```rust
use syntect::parsing::SyntaxSet;
use syntect::highlighting::ThemeSet;

pub struct Highlighter {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
    theme_name: String,
    cache: RwLock<HashMap<(String, String), Vec<Line<'static>>>>,
}

impl Highlighter {
    pub fn highlight_code(&self, code: &str, lang: &str) -> Vec<Line<'_>> {
        // 缓存 key = (code_hash, lang)
        // 缓存命中直接返回
        let syntax = self.syntax_set.find_syntax_by_token(lang)
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text());
        // ...(syntect 高亮逻辑)
        Vec::new()
    }
}
```

### 5.2 Diff 渲染

```rust
fn render_diff(patch: &str, theme: &Theme) -> Paragraph<'_> {
    let mut lines = Vec::new();
    for line in patch.lines() {
        let style = match line.chars().next() {
            Some('+') => theme.diff_add,
            Some('-') => theme.diff_remove,
            Some('@') => theme.diff_hunk,
            _ => theme.diff_context,
        };
        lines.push(Line::from(Span::styled(line.to_string(), style)));
    }
    Paragraph::new(lines)
}
```

## 6. Input 面板

```rust
pub struct InputState {
    pub buffer: String,
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_idx: Option<usize>,
    pub mode: InputMode,
}

pub enum InputMode {
    Normal,
    SlashCommand { completions: Vec<String>, selected: usize },
    AskingApproval { options: Vec<PermissionOption>, reply: oneshot::Sender<PermissionDecision> },
    AwaitingHumanInput { phase: Phase, reply: oneshot::Sender<HumanAnswer> },
}
```

支持:

- 多行(Shift+Enter)
- 历史(上下箭头)
- `/` 开头补全 slash command
- `@` 开头补全文件路径
- `AwaitingHumanInput` 模式(见 07 §1.2):显示 phase 和 prompt,用户回车后 `reply_tx.send`。

## 7. Status 面板(顶部状态栏)

```rust
pub struct StatusState {
    pub model: String,
    pub ctx_pct: u8,
    pub branch: String,
    pub duration: String,
    pub developer: String,
    pub task_count: u32,
    pub rate_limits: RateLimits,
    pub current_phase: Option<(Phase, u32, u32)>,  // (phase, index, total)
    pub flush_errors: u32,   // SessionWriter 的 flush 失败计数
}
```

渲染:

```
Opus 4.7 (200K) · ctx 45% · feature/user-auth · 12m · alice · 3 tasks · 5h 23%
Pipeline: implement 3/6  |  Ralph iter 2/5  |  flush errors: 0
```

数据源:

- 模型 / ctx:从 `SessionState.usage`
- branch:`git branch --show-current`
- duration:从 session 开始
- developer:`.sakura/developer.toml`
- task_count:`.sakura/tasks/` 扫描
- rate_limits:provider 响应里带的
- current_phase:从 `AppState.pipeline`
- flush_errors:从 `FlushMetric` 订阅

## 8. Task 面板(可选)

```
┌─ Tasks ─────────────────────────┐
│ ● user-auth (implement 3/6)      │
│ ○ user-profile (planning 0/6)    │
│ ● bug-fix-42 (check 4/6)         │
└──────────────────────────────────┘
```

```rust
pub fn render_task_panel(tasks: &[Arc<Task>], rect: Rect, f: &mut Frame) {
    let items: Vec<ListItem> = tasks.iter().map(|t| {
        let status_icon = match t.status {
            TaskStatus::InProgress => "●",
            TaskStatus::Planning => "○",
            TaskStatus::Review => "◐",
            TaskStatus::Completed => "✓",
            TaskStatus::Rejected => "✗",
            TaskStatus::Paused => "⏸",
        };
        let phase_info = format!("{}/{}", t.state.current, t.pipeline.phases.len());
        ListItem::new(format!("{status_icon} {} ({phase_info})", t.name))
    }).collect();

    let list = List::new(items).block(Block::default().borders(Borders::ALL).title("Tasks"));
    f.render_widget(list, rect);
}
```

## 9. TUI 快捷键

| 键 | 动作 |
|----|------|
| Enter | 提交 |
| Shift+Enter | 换行 |
| Ctrl+C | 中止当前 turn |
| Ctrl+D | 退出 |
| PgUp/PgDn | 滚动 transcript |
| Ctrl+L | 清屏(不清 session) |
| Ctrl+R | 搜索历史 |
| F1 | 帮助 |
| F2 | 切换 task 面板 |
| F3 | 切换 pipeline 面板 |
| F4 | 切换 registry 面板 |

## 10. Pipeline 面板

```
┌─ Pipeline: user-auth ────────────────────────┐
│  [✓] research     (Sonnet, 8m, $0.12)        │
│  [✓] plan         (Opus, 4m, $0.45)          │
│  [✓] implement    (Sonnet, 23m, $0.34, cached)│
│  [►] check        (Haiku, iter 3/5)          │  ← 当前
│       ❌ pnpm typecheck failed: 3 errors      │
│  [ ] finish                                  │
│  [ ] create-pr                               │
│                                              │
│  Total: $0.91 · Duration: 35m                │
└──────────────────────────────────────────────┘
```

### 10.1 PipelineUiSnapshot(由 pipeline 层产出)

审查 §11.4 的回应:不再让 TUI 自己拼 phase 状态。`sakura-pipeline` 的 `PipelineEngine` 周期性或事件触发地发 `SessionEvent::PipelineUiSnapshot`:

```rust
// 定义在 sakura-proto

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineUiSnapshot {
    pub task_id: String,
    pub task_name: String,
    pub phases: Vec<PhaseEntryUi>,
    pub total_cost: f64,
    pub total_duration: Duration,
    pub current_observability: Option<ObservabilitySnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseEntryUi {
    pub index: u32,
    pub phase: Phase,
    pub role: AgentRole,
    pub status: PhaseStatus,
    pub iteration: Option<(u32, u32)>,
    pub cost: f64,
    pub duration: Duration,
    pub detail: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PhaseStatus {
    Pending,
    InProgress,
    Completed,
    Skipped,
    Failed(String),
}
```

TUI 消费:

```rust
fn render_pipeline_panel(snap: &PipelineUiSnapshot, rect: Rect, f: &mut Frame, theme: &Theme) {
    let block = Block::default().borders(Borders::ALL)
        .title(format!("Pipeline: {}", snap.task_name));
    let inner = block.inner(rect);
    f.render_widget(block, rect);

    let mut lines = Vec::new();
    for entry in &snap.phases {
        let icon = match entry.status {
            PhaseStatus::Skipped | PhaseStatus::Completed => "[✓]",
            PhaseStatus::InProgress => "[►]",
            PhaseStatus::Failed(_) => "[✗]",
            PhaseStatus::Pending => "[ ]",
        };
        let style = match entry.status {
            PhaseStatus::Completed | PhaseStatus::Skipped => theme.success,
            PhaseStatus::InProgress => theme.in_progress,
            PhaseStatus::Failed(_) => theme.error,
            PhaseStatus::Pending => theme.muted,
        };
        let mut line = format!("{icon} {} ({})", entry.phase.canonical_name(),
            entry.model.as_deref().unwrap_or("-"));
        if let Some((iter, max)) = entry.iteration {
            line.push_str(&format!(" iter {iter}/{max}"));
        }
        if !entry.duration.is_zero() {
            line.push_str(&format!(", {}m, ${:.2}", entry.duration.as_secs() / 60, entry.cost));
        }
        lines.push(Line::from(Span::styled(line, style)));
        if let Some(detail) = &entry.detail {
            lines.push(Line::from(Span::styled(format!("     {}", detail), theme.muted)));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(format!(
        "Total: ${:.2} · Duration: {}m",
        snap.total_cost, snap.total_duration.as_secs() / 60,
    )));

    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(para, inner);
}
```

## 11. Ralph Loop 迭代显示

当 check phase 触发 Ralph Loop,在 Pipeline 面板 / detail 行显示:

```
[►] check (Haiku, iter 3/5)
     ❌ pnpm typecheck failed: 3 errors
     → Fixed import in src/auth.ts
     → Running typecheck again...
```

对应的 `detail` 字段由 `PipelineEngine` 在 `PipelineUiSnapshot` 里填。

## 12. Agent Registry 视图(事件驱动)

**审查 §11.3 的回应**:不再 5s 轮询 registry.list()。用 `notify` crate 监听 registry.json 的 mtime,change 时重新加载并发 `RegistryUiSnapshot`。

```rust
pub async fn registry_watcher_task(
    registry: Arc<Registry>, event_tx: mpsc::Sender<AppEvent>,
) -> Result<(), WatcherError> {
    let (notify_tx, mut notify_rx) = tokio::sync::mpsc::channel::<()>(16);
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            if matches!(event.kind, notify::EventKind::Modify(_) | notify::EventKind::Create(_)) {
                let _ = notify_tx.blocking_send(());
            }
        }
    })?;
    watcher.watch(registry.file_path(), notify::RecursiveMode::NonRecursive)?;

    while notify_rx.recv().await.is_some() {
        match registry.snapshot().await {
            Ok(snap) => {
                event_tx.send(AppEvent::RegistryUpdate(snap)).await.ok();
            }
            Err(e) => {
                tracing::warn!(?e, "registry snapshot failed");
            }
        }
    }
    Ok(())
}

pub fn render_registry_panel(snap: &RegistrySnapshot, rect: Rect, f: &mut Frame, theme: &Theme) {
    let block = Block::default().borders(Borders::ALL).title("Active Agents");
    f.render_widget(block.clone(), rect);
    let inner = block.inner(rect);

    let mut lines = Vec::new();
    for agent in &snap.agents {
        let status_icon = if agent.is_alive { "●" } else { "✗" };
        let style = if agent.is_alive { theme.success } else { theme.error };
        lines.push(Line::from(Span::styled(
            format!("{status_icon} {} (PID {})", agent.id, agent.pid),
            style,
        )));
        lines.push(Line::from(Span::styled(
            format!("  Task: {}", agent.task_dir.display()),
            theme.muted,
        )));
        lines.push(Line::from(Span::styled(
            format!("  Phase: {}", agent.current_phase.map(|p| format!("{p:?}")).unwrap_or_default()),
            theme.muted,
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(format!(
        "Total: {} ({} running, {} dead)",
        snap.agents.len(),
        snap.agents.iter().filter(|a| a.is_alive).count(),
        snap.agents.iter().filter(|a| !a.is_alive).count(),
    )));

    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(para, inner);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrySnapshot {
    pub agents: Vec<AgentEntryUi>,
    pub snapshot_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEntryUi {
    pub id: String,
    pub pid: u32,
    pub task_dir: PathBuf,
    pub worktree_path: PathBuf,
    pub role: AgentRole,
    pub current_phase: Option<Phase>,
    pub is_alive: bool,
    pub last_seen: DateTime<Utc>,
}
```

## 13. 主题

```rust
pub struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub muted: Style,
    pub user_msg: Style,
    pub assistant_msg: Style,
    pub tool_call: Style,
    pub success: Style,
    pub error: Style,
    pub warning: Style,
    pub in_progress: Style,
    pub diff_add: Style,
    pub diff_remove: Style,
    pub diff_context: Style,
    pub diff_hunk: Style,
}

impl Theme {
    pub fn dark() -> Self { /* ... */ Self::default_dark() }
    pub fn light() -> Self { /* ... */ Self::default_light() }
    pub fn colorblind_dark() -> Self { /* 用形状+颜色 */ Self::colorblind() }
}
```

## 14. 配置

```toml
[tui]
theme = "dark"
panels = ["transcript", "input", "status", "pipeline"]
show_thinking = true
show_tool_details = "always"   # always | on_error | never
spinner = "dots"
redraw_strategy = "dirty"       # dirty | always_60hz
```

## 15. 性能

- **脏检测**(§4):空闲不重绘。
- **每帧只算一次 layout**。
- **Paragraph 缓存**:`Vec<Line>` 不要每帧重建。
- **长 transcript 只渲染可见窗口**。
- **语法高亮缓存**:按 (code_hash, lang) 缓存结果。
- **Event 驱动**:不用定时轮询。

## 16. 背压

TUI 对 event_rx 的 channel 背压策略见 01 §13.1:

- TextDelta 满时丢(保关键事件)
- PipelineUiSnapshot 满时丢老保新

## 17. 测试

```rust
#[test]
fn test_pipeline_panel_renders_correctly() {
    let snap = PipelineUiSnapshot {
        task_id: "user-auth".into(),
        task_name: "user-auth".into(),
        phases: vec![
            PhaseEntryUi { index: 1, phase: Phase::Research, role: AgentRole::Research,
                status: PhaseStatus::Completed, iteration: None, cost: 0.12, duration: Duration::from_secs(8*60),
                detail: None, model: Some("Sonnet".into()) },
            PhaseEntryUi { index: 2, phase: Phase::Plan, role: AgentRole::Plan,
                status: PhaseStatus::InProgress, iteration: None, cost: 0.0, duration: Duration::ZERO,
                detail: None, model: Some("Opus".into()) },
        ],
        total_cost: 0.12,
        total_duration: Duration::from_secs(8*60),
        current_observability: None,
    };

    let backend = ratatui::backend::TestBackend::new(80, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| {
        render_pipeline_panel(&snap, f.size(), f, &Theme::dark())
    }).unwrap();
    let buffer = terminal.backend().buffer();
    let s: String = buffer.content().iter().map(|c| c.symbol()).collect();
    assert!(s.contains("Pipeline:"));
    assert!(s.contains("[✓] research"));
    assert!(s.contains("[►] plan"));
}

#[tokio::test]
async fn test_dirty_detection_avoids_redraw_when_idle() {
    let mut app = App::test_app().await;
    let redraws_before = app.redraw_count();

    // 无事件 1 秒
    tokio::time::sleep(Duration::from_secs(1)).await;
    app.run_once_non_blocking().await.unwrap();

    let redraws_after = app.redraw_count();
    assert_eq!(redraws_before, redraws_after, "no redraws should happen when idle");

    // 发事件
    app.event_tx().send(AppEvent::Session(SessionEvent::TextDelta {
        message_id: MessageId::new(), delta: "hi".into(),
    })).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    app.run_once_non_blocking().await.unwrap();

    assert_eq!(app.redraw_count(), redraws_after + 1);
}

#[tokio::test]
async fn test_registry_watcher_no_poll() {
    let tmp = tempdir().unwrap();
    let registry = Arc::new(Registry::open_at(tmp.path().join("registry.json")).unwrap());
    let (tx, mut rx) = mpsc::channel(16);
    tokio::spawn(registry_watcher_task(registry.clone(), tx));

    // 初始没有事件
    assert!(tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.is_err());

    // 写 registry,watcher 应该在 ~100ms 内触发
    registry.add(test_agent_entry()).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert!(matches!(event, AppEvent::RegistryUpdate(_)));
}
```

## 18. 本文档位置

- **底层**:agent loop(01-agent-loop.md)
- **事件源**:sakura-agent + sakura-pipeline(PipelineUiSnapshot 由 pipeline 产出)
- **配置**:11-cli-config.md
- **运行时不变量**:00 §14

---

下一份文档(`11-cli-config.md`)定义 CLI 命令和配置,修正 clap 参数不一致,加入 `--dispatch-compat`。
