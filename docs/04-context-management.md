# 04. Sakura Code · 上下文管理

本文档规定 `sakura-context`:让对话装进模型上下文窗口的子系统。它实现两层压缩策略(微截断 + session 级摘要)、session 记忆抽取循环、投影时折叠和历史裁剪。它也拥有跨 session 持久化的 memory 目录(`~/.sakura/memory`、`.sakura/memory`)。

**本次修订要点**(回应审查 §5):

- **Context 注入单轨**(§12):删除 PreApiPipeline 里的 `ContextManifestPass`,所有流水线 prompt 改写只走 Hook 层(`SakuraContextInjector`)。
- **InjectionMode 区分严格/宽松**(§12.4):`StrictPipeline` 遇到坏 jsonl 硬失败;`BestEffortInteractive` warn+skip。
- **InjectionBudget 限制注入大小**(§12.5):token 预算 + 文件数上限 + 溢出策略。
- **`build_prompt` 用 handlebars**(§12.6):替代字符串 replace,支持模板变量。
- **删除硬编码 legacy fallback**:`check` 不再回退到 `.claude/commands/trellis/check.md`,只从 `check.jsonl` 读。

**融合要点**:本次重写在第 12 节新增 **JSONL Context Manifest 机制**——这是 Trellis 的 `inject-subagent-context.py` 在 Sakura 的类型化重构。流水线中每个 phase 的 agent 通过这个机制获得预先策划好的上下文集合。

---

## 1. 问题陈述

模型上下文窗口是有限的(Claude 200K,GPT 400K,Gemini 2M)。一个长 session 会不断累积消息:tool result、thinking 块、多图附件。必须在三个时机之一压缩:

1. **接收时**(tool 返回)——对超大 tool result 做**微压缩**(无 API 调用)。
2. **发送前**(快要超 context limit)——做**主动 collapse**(无 API 调用)。
3. **错误后**(provider 报 PromptTooLong)——做**session summary**(1 次 API 调用生成摘要)。

每层都有特定代价和收益,必须按顺序尝试:微压缩 → collapse → session summary → 报错。

## 2. 架构

```
┌──────────────────────────────────────────────────────────────┐
│                     Compactor (入口)                           │
│                                                               │
│   ┌─────────────┐   ┌──────────────┐   ┌──────────────┐     │
│   │ Microcompact│   │ Collapse     │   │ SessionSummary│    │
│   │   (无 API)   │   │  (无 API)    │   │   (1 API 调用) │   │
│   └─────────────┘   └──────────────┘   └──────────────┘     │
│                                                               │
│   ┌──────────────────────────────────────────────────────┐   │
│   │ CompressionPlanner                                    │   │
│   │ 输入:messages + budget + provider 能力                 │   │
│   │ 输出:CompressionPlan(哪些 pass 要跑)                  │   │
│   └──────────────────────────────────────────────────────┘   │
└──────────────────────────────────────────────────────────────┘

★ 新增:ContextManifestInjector(流水线用,在 sakura-hook,不是 sakura-context)
   读 *.jsonl 文件 → 把文件内容拼进 prompt
   【由 Hook 层调用,不在 PreApiPipeline】
```

## 3. 核心类型

```rust
// crates/sakura-context/src/lib.rs

pub struct Compactor {
    planner: CompressionPlanner,
    token_counter: Arc<dyn TokenCounter>,
    summary_provider: Arc<dyn ModelProvider>,
    summary_model: ModelId,
}

pub struct CompressionPlan {
    pub passes: Vec<CompressionPass>,
    pub estimated_savings: u64,
}

pub enum CompressionPass {
    Microcompact { targets: Vec<MessageIdx>, policy: MicrocompactPolicy },
    Collapse { targets: Vec<MessageIdx>, policy: CollapsePolicy },
    SessionSummary { boundary: MessageIdx, extract_memories: bool },
}

pub struct MicrocompactPolicy {
    pub head_keep: usize,
    pub tail_keep: usize,
    pub summary_len: usize,
}

pub struct CollapsePolicy {
    pub min_age_turns: usize,
    pub preserve_tool_ids: BTreeSet<ToolUseId>,
}
```

## 4. Microcompact(微压缩)

对单条超大 tool result 做头-尾-摘要三段截断。无 API 调用。

```rust
pub enum MicrocompactResult {
    Skipped,
    Applied { bytes_saved: u64 },
}

pub fn microcompact(
    msg: &mut Message, policy: &MicrocompactPolicy,
) -> MicrocompactResult {
    let Message::ToolResult(tr) = msg else { return MicrocompactResult::Skipped; };
    if tr.total_bytes < 2048 { return MicrocompactResult::Skipped; }

    let original = tr.content.clone();
    let lines: Vec<&str> = original.lines().collect();
    if lines.len() < policy.head_keep + policy.tail_keep + 5 {
        return MicrocompactResult::Skipped;
    }

    let head = lines[..policy.head_keep].join("\n");
    let tail = lines[lines.len() - policy.tail_keep..].join("\n");
    let middle_count = lines.len() - policy.head_keep - policy.tail_keep;

    tr.content = format!(
        "{head}\n\n... [{middle_count} lines truncated] ...\n\n{tail}"
    );
    tr.truncated = true;

    MicrocompactResult::Applied {
        bytes_saved: (original.len() - tr.content.len()) as u64,
    }
}
```

## 5. Collapse(折叠)

对老消息做**向后折叠**——从尾往头走,找可以合并的 pattern(比如连续的 Read 调用合并成一个 "Read X files" 摘要)。

```rust
pub struct CollapseResult {
    pub bytes_saved: u64,
    pub segments_collapsed: usize,
}

pub fn collapse_backwards(
    messages: &mut Vec<Message>, policy: &CollapsePolicy,
) -> CollapseResult {
    let cutoff = messages.len().saturating_sub(policy.min_age_turns);
    let mut saved = 0u64;
    let mut segs = 0;

    let segments = identify_collapsible(&messages[..cutoff]);

    for segment in segments.into_iter().rev() {
        let old_bytes: usize = messages[segment.range.clone()].iter()
            .map(|m| m.len_bytes()).sum();
        let summary = summarize_segment(&messages[segment.range.clone()]);
        messages.splice(segment.range.clone(), vec![Message::System(SystemMessage::CollapseMarker {
            summary,
            original_range: segment.range,
        })]);
        saved += old_bytes as u64;
        segs += 1;
    }

    CollapseResult { bytes_saved: saved, segments_collapsed: segs }
}

struct CollapsibleSegment {
    range: std::ops::Range<usize>,
}

fn identify_collapsible(msgs: &[Message]) -> Vec<CollapsibleSegment> {
    // 模式:
    // 1. 连续 3+ 个 Read/Glob/Grep → 合并成 "探索了 N 个文件"
    // 2. 失败的 tool call + 重试成功 → 只保留最后一次
    // 3. 冗长的 prose → 用 haiku 提取要点(可选,不做就跳过)
    Vec::new()  // stub,实际实现见 crate 源码
}
```

## 6. SessionSummary(session 摘要)

调用一次 API 把整个对话摘要成一个 `compact_boundary` 消息。

```rust
impl Compactor {
    pub async fn session_summary(
        &self, messages: &[Message], cutoff: MessageIdx,
    ) -> Result<CompactBoundary, CompactionError> {
        let to_summarize = &messages[..cutoff.0];
        let prompt = build_summary_prompt(to_summarize);
        let request = ChatRequest {
            model: self.summary_model.split_once('/').map(|(_, m)| m.to_string()).unwrap_or(self.summary_model.clone()),
            messages: vec![Message::User(UserMessage::text(prompt))],
            system: Some(include_str!("prompts/summary_system.md").into()),
            max_output_tokens: 4000,
            temperature: Some(0.2),
            top_p: None,
            stop_sequences: vec![],
            thinking: ThinkingConfig::default(),
            cache_control: CacheControl::default(),
            response_format: None,
            extra: serde_json::Value::Null,
            tools: vec![],
        };

        let mut stream = self.summary_provider.chat(request).await?;
        let mut summary = String::new();
        use futures::StreamExt;
        while let Some(event) = stream.next().await {
            if let ChatEvent::TextDelta { delta, .. } = event {
                summary.push_str(&delta);
            }
        }

        let memories = extract_memories_from(&summary);
        if !memories.is_empty() {
            self.memory_writer.write_all(&memories).await?;
        }

        Ok(CompactBoundary {
            at: cutoff,
            summary,
            model_used: self.summary_model.clone(),
            timestamp: chrono::Utc::now(),
        })
    }
}
```

## 7. CompressionPlanner

```rust
pub struct CompressionPlanner;

impl CompressionPlanner {
    pub fn plan(
        &self, state: &SessionState, budget: &CostBudget, required_tokens: u64,
    ) -> CompressionPlan {
        let current = self.estimate_tokens(&state.messages);
        let budget_tokens = state.context_window.saturating_sub(required_tokens + 4000);

        if current <= budget_tokens {
            return CompressionPlan { passes: vec![], estimated_savings: 0 };
        }

        let mut passes = vec![];
        let mut remaining = current - budget_tokens;

        let mc_targets = self.find_oversized_tool_results(&state.messages);
        if !mc_targets.is_empty() {
            passes.push(CompressionPass::Microcompact {
                targets: mc_targets.clone(),
                policy: MicrocompactPolicy { head_keep: 40, tail_keep: 20, summary_len: 200 },
            });
            remaining = remaining.saturating_sub(self.estimate_mc_savings(&state.messages, &mc_targets));
        }

        if remaining > 0 {
            let col_targets = self.find_collapsible(&state.messages);
            if !col_targets.is_empty() {
                passes.push(CompressionPass::Collapse {
                    targets: col_targets.clone(),
                    policy: CollapsePolicy { min_age_turns: 3, preserve_tool_ids: BTreeSet::new() },
                });
                remaining = remaining.saturating_sub(self.estimate_collapse_savings(&state.messages, &col_targets));
            }
        }

        if remaining > 0 {
            let boundary = self.find_summary_boundary(&state.messages);
            passes.push(CompressionPass::SessionSummary {
                boundary, extract_memories: true,
            });
        }

        CompressionPlan {
            passes,
            estimated_savings: current.saturating_sub(budget_tokens),
        }
    }
}
```

## 8. Memory 目录

跨 session 持久化的记忆文件。

```
~/.sakura/memory/
├── MEMORY.md
├── user_role.md
├── feedback_testing.md
├── project_auth.md
└── reference_linear.md
```

每个 memory 文件有 frontmatter:

```markdown
---
name: 用户角色
description: 用户是 backend engineer
type: user
---

用户是一个 backend engineer,关注 API 性能。
```

```rust
pub struct MemoryDir {
    path: PathBuf,
    index: Arc<RwLock<MemoryIndex>>,
}

pub struct MemoryIndex {
    entries: Vec<MemoryEntry>,
}

pub struct MemoryEntry {
    pub name: String,
    pub description: String,
    pub memory_type: MemoryType,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_at: DateTime<Utc>,
}

pub enum MemoryType {
    User,
    Feedback,
    Project,
    Reference,
}

impl MemoryDir {
    pub async fn load(path: PathBuf) -> Result<Self, MemoryError> {
        let entries = scan_dir(&path).await?;
        Ok(Self {
            path, index: Arc::new(RwLock::new(MemoryIndex { entries })),
        })
    }

    pub async fn save_new(&self, entry: MemoryEntry, content: &str) -> Result<(), MemoryError> {
        let file_path = self.path.join(&entry.path);
        let full = format!(
            "---\nname: {}\ndescription: {}\ntype: {:?}\n---\n\n{}",
            entry.name, entry.description, entry.memory_type, content,
        );
        tokio::fs::write(&file_path, full).await?;
        self.append_to_index(&entry).await?;
        self.index.write().await.entries.push(entry);
        Ok(())
    }
}
```

## 9. SessionStart 注入 memory

SessionStart Hook 把 `MEMORY.md` 加到 system prompt。这是一个 `RustHook` impl(见 09 §10 的统一 trait):

```rust
pub struct MemoryInjector {
    pub memory_dir: PathBuf,
}

#[async_trait]
impl RustHook for MemoryInjector {
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::SessionStart]
    }

    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        let Some(memory_content) = read_memory_index(&self.memory_dir).await? else {
            return Ok(HookEffect::ObserveOnly);
        };
        // 通过 EmitObservation 让 engine 把 memory 注入到 system_prefix_overlay
        Ok(HookEffect::EmitObservation(PhaseObservation::MemoryLoaded(memory_content)))
    }
}
```

## 10. Token 估算

```rust
pub trait TokenCounter: Send + Sync {
    fn count(&self, messages: &[Message]) -> u64;
}

pub struct TiktokenCounter(tiktoken_rs::CoreBPE);

impl TokenCounter for TiktokenCounter {
    fn count(&self, messages: &[Message]) -> u64 {
        messages.iter().map(|m| {
            self.0.encode_with_special_tokens(&m.to_text()).len() as u64
        }).sum()
    }
}
```

注意:这个 counter 用于**预算估算**。做"是否 prompt too long"的硬决策时用 `ModelProvider::enforced_limit_tokens`(见 02 §2)。

## 11. 错误

```rust
#[derive(thiserror::Error, Debug)]
pub enum CompactionError {
    #[error("provider: {0}")]
    Provider(#[from] ProviderError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("no progress made")]
    NoProgress,
    #[error("budget exhausted")]
    BudgetExhausted,
}
```

## 12. JSONL Context Manifest(流水线核心)

**设计决策(审查 §5.1 的回应)**:

这个机制是**上下文注入**的入口。它与 Compactor 是**互补关系**:

- **Compactor**:压缩已有内容(向历史做减法)。
- **ContextInjector**:主动注入新内容(向 user message 做加法)。

**关键规则**:流水线相关的 prompt 改写只通过 Hook 层(`SakuraContextInjector` as `RustHook`)发生,**不**走 PreApiPipeline。这修正了原设计中两处都能注入导致冲突的问题。PreApiPipeline 只做通用的压缩/trim/cache 相关 pass;context manifest 注入是 Hook 层 specialized action。

### 12.1 为什么需要?

传统 agent loop 里,AI 主动读文件:

```
AI: 我要看看 auth 怎么实现的。
AI: 调 Read(".../spec/backend/api/conventions.md")
AI: 调 Read(".../spec/backend/api/error-handling.md")
AI: 调 Glob("**/middleware/*.ts")
AI: 调 Read("src/middleware/auth.ts")
AI: ... 20 轮之后才开始写代码
```

问题:

- AI 读的可能不对(遗漏关键 spec)
- AI 重复读(缓存没用上)
- AI 浪费 context(读了不相关的东西)

流水线模式下,**plan agent 提前决定 implement agent 需要读什么**,写进 jsonl:

```jsonl
// .sakura/tasks/02-03-user-auth/implement.jsonl
{"file": ".sakura/spec/backend/api/conventions.md", "reason": "API conventions"}
{"file": ".sakura/spec/backend/api/error-handling.md", "reason": "Error handling"}
{"file": "src/middleware/auth.ts", "reason": "Existing auth pattern"}
{"file": ".sakura/spec/guides/", "type": "directory", "reason": "General guides"}
```

然后 ContextInjector 在 PreToolUse 时把这些文件的**内容**拼进 prompt。AI 一上来就有完整上下文。

### 12.2 ContextEntry 类型

```rust
// crates/sakura-task/src/manifest.rs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEntry {
    #[serde(default)]
    pub file: Option<PathBuf>,
    #[serde(default)]
    pub path: Option<PathBuf>,  // 别名(兼容 Trellis)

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
```

### 12.3 ContextManifest

```rust
pub struct ContextManifest {
    pub path: PathBuf,
    pub entries: Vec<ContextEntry>,
}

#[derive(Debug, Clone, Copy)]
pub enum InjectionMode {
    StrictPipeline,          // 坏行 → 硬 error
    BestEffortInteractive,   // 坏行 → warn+skip
}

impl ContextManifest {
    /// 宽松加载:坏行 warn + skip。
    pub async fn load_lenient(task_dir: &Path, agent_name: &str) -> Result<Self, ManifestError> {
        Self::load_with_mode(task_dir, agent_name, InjectionMode::BestEffortInteractive).await
    }

    /// 严格加载:第一个坏行就失败。给流水线 phase 用。
    pub async fn load_strict(task_dir: &Path, agent_name: &str) -> Result<Self, ManifestError> {
        Self::load_with_mode(task_dir, agent_name, InjectionMode::StrictPipeline).await
    }

    async fn load_with_mode(
        task_dir: &Path, agent_name: &str, mode: InjectionMode,
    ) -> Result<Self, ManifestError> {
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
                Err(e) => match mode {
                    InjectionMode::StrictPipeline => {
                        return Err(ManifestError::MalformedEntry {
                            file: path.clone(),
                            line: line_no + 1,
                            error: e.to_string(),
                        });
                    }
                    InjectionMode::BestEffortInteractive => {
                        tracing::warn!(line = line_no + 1, error = %e, "skipping malformed entry");
                    }
                },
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

#[derive(thiserror::Error, Debug)]
pub enum ManifestError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("malformed entry at {file}:{line}: {error}")]
    MalformedEntry { file: PathBuf, line: usize, error: String },
    #[error("missing path (neither `file` nor `path` set)")]
    MissingPath,
}
```

### 12.4 InjectionBudget(本次新增)

```rust
// crates/sakura-hook/src/injection_budget.rs

#[derive(Debug, Clone)]
pub struct InjectionBudget {
    pub max_tokens: u32,
    pub max_files: u32,
    pub max_file_bytes: u64,
    pub overflow_strategy: OverflowStrategy,
}

impl Default for InjectionBudget {
    fn default() -> Self {
        Self {
            max_tokens: 50_000,
            max_files: 30,
            max_file_bytes: 500_000,  // 500KB per file
            overflow_strategy: OverflowStrategy::TruncateTail,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum OverflowStrategy {
    TruncateTail,       // 截掉尾部文件
    SummarizeEach,      // 对每个超 5K 的文件跑小模型摘要
    Error,              // 报错让 plan agent 重新选
}
```

### 12.5 ContextInjector as RustHook

```rust
// crates/sakura-hook/src/context_injector.rs

pub struct SakuraContextInjector {
    pub task_store: Arc<dyn TaskStore>,
    pub file_reader: Arc<dyn FileReader>,
    pub budget: InjectionBudget,
    pub token_counter: Arc<dyn TokenCounter>,
}

pub struct InjectionContext<'a> {
    pub tool_name: &'a str,
    pub subagent_role: AgentRole,
    pub original_prompt: &'a str,
    pub task_dir: Option<&'a Path>,
    pub project_root: &'a Path,
    pub is_finish_phase: bool,
    pub mode: InjectionMode,
}

#[async_trait]
impl RustHook for SakuraContextInjector {
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::PreToolUse]
    }

    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        let HookEvent::PreToolUse { invocation, pipeline_ctx, project_root } = event else {
            return Ok(HookEffect::ObserveOnly);
        };

        if !matches!(invocation.name.as_str(), "Task" | "Agent") {
            return Ok(HookEffect::ObserveOnly);
        }

        let role = parse_role(&invocation.args)?;
        let original_prompt = extract_prompt(&invocation.args)?;
        let task_dir = pipeline_ctx.map(|c| c.task_dir.as_path());

        let inj_ctx = InjectionContext {
            tool_name: invocation.name.as_str(),
            subagent_role: role,
            original_prompt: &original_prompt,
            task_dir,
            project_root,
            is_finish_phase: original_prompt.contains("[finish]"),
            mode: if pipeline_ctx.is_some() {
                InjectionMode::StrictPipeline
            } else {
                InjectionMode::BestEffortInteractive
            },
        };

        let Some(new_prompt) = self.inject(&inj_ctx).await? else {
            return Ok(HookEffect::ObserveOnly);
        };
        let mut new_inv = invocation.clone();
        new_inv.args["prompt"] = serde_json::Value::String(new_prompt);
        Ok(HookEffect::RewriteInvocation(new_inv))
    }
}

impl SakuraContextInjector {
    async fn inject(&self, ctx: &InjectionContext<'_>) -> Result<Option<String>, InjectionError> {
        let role = ctx.subagent_role;

        // 1. 构造 context（不再硬编码 legacy fallback）
        let context_text = match role {
            AgentRole::Implement => self.build_implement_context(ctx).await?,
            AgentRole::Check if ctx.is_finish_phase => self.build_finish_context(ctx).await?,
            AgentRole::Check => self.build_check_context(ctx).await?,
            AgentRole::Debug => self.build_debug_context(ctx).await?,
            AgentRole::Research => self.build_research_context(ctx).await?,
            _ => return Ok(None),
        };

        if context_text.is_empty() {
            return Ok(None);
        }

        // 2. 预算检查
        let token_est = self.token_counter.count(&[Message::User(UserMessage::text(&context_text))]);
        if token_est > self.budget.max_tokens as u64 {
            match self.budget.overflow_strategy {
                OverflowStrategy::Error => {
                    return Err(InjectionError::BudgetExceeded {
                        estimated: token_est,
                        budget: self.budget.max_tokens as u64,
                    });
                }
                OverflowStrategy::TruncateTail => {
                    // 先保留前面的文件,尾部 drop
                    let _ = token_est;  // log
                }
                OverflowStrategy::SummarizeEach => {
                    // 对超 5K 的文件调小模型摘要(省略实现)
                }
            }
        }

        // 3. 用 handlebars 构造 prompt
        let prompt = self.build_prompt(role, &context_text, ctx.original_prompt)?;
        Ok(Some(prompt))
    }

    async fn build_implement_context(&self, ctx: &InjectionContext<'_>) -> Result<String, InjectionError> {
        let task_dir = ctx.task_dir.ok_or(InjectionError::MissingTaskDir)?;
        let mut parts = Vec::new();
        let mut files_included = 0u32;
        let mut tokens_so_far: u64 = 0;

        let manifest_load = match ctx.mode {
            InjectionMode::StrictPipeline => ContextManifest::load_strict,
            InjectionMode::BestEffortInteractive => ContextManifest::load_lenient,
        };

        // 1. implement.jsonl(fallback 到 spec.jsonl)
        let mut manifest = manifest_load(task_dir, "implement").await?;
        if manifest.entries.is_empty() {
            manifest = manifest_load(task_dir, "spec").await?;
        }

        for entry in &manifest.entries {
            if files_included >= self.budget.max_files { break; }
            let path = entry.resolve_path().ok_or(InjectionError::MissingPath)?;
            let resolved = ctx.project_root.join(path);
            let content = match entry.r#type {
                EntryType::File => self.file_reader.read(&resolved, self.budget.max_file_bytes).await?,
                EntryType::Directory => self.file_reader.read_dir_md(&resolved, 20, self.budget.max_file_bytes).await?,
            };
            let reason = entry.reason.as_deref().unwrap_or("");
            let part = format!("=== {} ({}) ===\n{}", path.display(), reason, content);
            let part_tokens = self.token_counter.count(&[Message::User(UserMessage::text(&part))]);

            if tokens_so_far + part_tokens > self.budget.max_tokens as u64 {
                match self.budget.overflow_strategy {
                    OverflowStrategy::TruncateTail => break,
                    OverflowStrategy::Error => {
                        return Err(InjectionError::BudgetExceeded {
                            estimated: tokens_so_far + part_tokens,
                            budget: self.budget.max_tokens as u64,
                        });
                    }
                    OverflowStrategy::SummarizeEach => {
                        // 跳过这个文件(实际实现:跑摘要)
                        continue;
                    }
                }
            }

            parts.push(part);
            files_included += 1;
            tokens_so_far += part_tokens;
        }

        // 2. prd.md
        if let Some(prd) = self.file_reader.read_if_exists(&task_dir.join("prd.md"), self.budget.max_file_bytes).await? {
            parts.push(format!("=== {}/prd.md (Requirements) ===\n{}", task_dir.display(), prd));
        }

        // 3. info.md
        if let Some(info) = self.file_reader.read_if_exists(&task_dir.join("info.md"), self.budget.max_file_bytes).await? {
            parts.push(format!("=== {}/info.md (Technical Design) ===\n{}", task_dir.display(), info));
        }

        Ok(parts.join("\n\n"))
    }

    async fn build_check_context(&self, ctx: &InjectionContext<'_>) -> Result<String, InjectionError> {
        // 仅从 check.jsonl 读,不再硬编码 fallback 到 .claude/commands/trellis/check.md
        let task_dir = ctx.task_dir.ok_or(InjectionError::MissingTaskDir)?;
        let manifest = match ctx.mode {
            InjectionMode::StrictPipeline => ContextManifest::load_strict(task_dir, "check").await?,
            InjectionMode::BestEffortInteractive => ContextManifest::load_lenient(task_dir, "check").await?,
        };
        // ... 同 build_implement_context
        Ok(String::new())  // stub
    }

    // 其他 build_*_context 类似

    fn build_prompt(&self, role: AgentRole, context: &str, original: &str) -> Result<String, InjectionError> {
        let template = match role {
            AgentRole::Implement => include_str!("prompts/implement.hbs"),
            AgentRole::Check => include_str!("prompts/check.hbs"),
            AgentRole::Finish => include_str!("prompts/finish.hbs"),
            AgentRole::Debug => include_str!("prompts/debug.hbs"),
            AgentRole::Research => include_str!("prompts/research.hbs"),
            _ => return Ok(original.to_string()),
        };
        // 使用 handlebars 而非 str::replace
        let mut hb = handlebars::Handlebars::new();
        hb.register_template_string("prompt", template)
            .map_err(|e| InjectionError::TemplateError(e.to_string()))?;
        hb.render("prompt", &serde_json::json!({
            "context": context,
            "task": original,
            "role": format!("{:?}", role),
        })).map_err(|e| InjectionError::TemplateError(e.to_string()))
    }
}

#[derive(thiserror::Error, Debug)]
pub enum InjectionError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("manifest: {0}")]
    Manifest(#[from] ManifestError),
    #[error("missing task dir")]
    MissingTaskDir,
    #[error("missing path")]
    MissingPath,
    #[error("budget exceeded: {estimated}/{budget}")]
    BudgetExceeded { estimated: u64, budget: u64 },
    #[error("template: {0}")]
    TemplateError(String),
}
```

### 12.6 prompt 模板(handlebars 格式)

`crates/sakura-hook/src/prompts/implement.hbs`:

```handlebars
# Implement Agent Task

You are the Implement Agent in the Sakura multi-agent pipeline.

## Your Context

All the information you need has been prepared for you:

{{context}}

---

## Your Task

{{task}}

---

## Workflow

1. Understand specs - All dev specs are injected above, understand them
2. Understand requirements - Read requirements document and technical design
3. Implement feature - Implement following specs and design
4. Self-check - Ensure code quality against check specs

## Important Constraints

- Do NOT execute git commit, only code modifications
- Follow all dev specs injected above
- Report list of modified/created files when done
```

**handlebars 的好处(审查 §5.5)**:

- 支持 `{{#each files}}`、`{{#if condition}}` 等结构
- 自动转义(防注入)
- 模板错误在加载时报,不是运行时字符串不匹配

### 12.7 与 PreToolUse Hook 的集成

`SakuraContextInjector` 是一个 `RustHook` impl(见上)。它注册到 `HookRegistry`:

```rust
let hook_registry = HookRegistryBuilder::new()
    .add_rust(Arc::new(SakuraContextInjector::new(task_store, file_reader, InjectionBudget::default(), token_counter)))
    .add_rust(Arc::new(RalphVerifier::new(worktree_config, task_store)))
    .add_shell_hooks_from(".sakura/settings.toml")
    .build();
```

所有 Hook 通过**统一的 RustHook trait**(见 09 §10)暴露。ContextInjector 不再是独立 trait。

## 13. 流水线下的压缩策略

### 13.1 每个 phase 独立 compactor

流水线的每个 phase 是一个独立 QueryEngine,各自有 compactor。一个 phase 的压缩不影响另一个 phase。

### 13.2 phase 间的上下文隔离

implement 的消息历史不进入 check 的上下文(否则 check 收到的 token 爆炸)。两个 phase 通过**文件系统**通信:

- implement 写代码(不 commit)
- check 读代码、运行 lint

每个 phase 启动新 QueryEngine,本来就不共享 state.messages,不需要额外 PhaseIsolationPass。

### 13.3 cache 跨 phase 复用

如果 plan/implement/check 都用同一模型,它们的 system + tool 可以被 provider 层面的 prompt cache 复用。每个 phase 的新增成本只是 user message + phase-specific context。

## 14. 测试

### 14.1 压缩测试

```rust
#[tokio::test]
async fn test_microcompact_oversized_tool_result() {
    let mut msg = Message::ToolResult(ToolResultMessage {
        content: "huge content ".repeat(1000),
        total_bytes: 12000,
        truncated: false,
        ..Default::default()
    });
    let result = microcompact(&mut msg, &MicrocompactPolicy {
        head_keep: 10, tail_keep: 10, summary_len: 100,
    });
    assert!(matches!(result, MicrocompactResult::Applied { bytes_saved: _ }));
}
```

### 14.2 Context Injector 测试

```rust
#[tokio::test]
async fn test_inject_implement_context() {
    let tmp = tempdir().unwrap();
    let task_dir = tmp.path().join("tasks/01-01-test");
    tokio::fs::create_dir_all(&task_dir).await.unwrap();
    tokio::fs::write(task_dir.join("implement.jsonl"),
        r#"{"file": "spec.md", "reason": "Main spec"}"#).await.unwrap();
    tokio::fs::write(tmp.path().join("spec.md"), "Spec content").await.unwrap();

    let injector = SakuraContextInjector::new(...);
    let ctx = InjectionContext {
        tool_name: "Task",
        subagent_role: AgentRole::Implement,
        original_prompt: "Do the thing",
        task_dir: Some(&task_dir),
        project_root: tmp.path(),
        is_finish_phase: false,
        mode: InjectionMode::StrictPipeline,
    };

    let result = injector.inject(&ctx).await.unwrap().unwrap();
    assert!(result.contains("Spec content"));
    assert!(result.contains("Do the thing"));
}

#[tokio::test]
async fn test_strict_mode_rejects_bad_jsonl() {
    let tmp = tempdir().unwrap();
    let task_dir = tmp.path().join("tasks/01-01-test");
    tokio::fs::create_dir_all(&task_dir).await.unwrap();
    tokio::fs::write(task_dir.join("implement.jsonl"),
        "{malformed json").await.unwrap();

    let result = ContextManifest::load_strict(&task_dir, "implement").await;
    assert!(matches!(result, Err(ManifestError::MalformedEntry { .. })));
}

#[tokio::test]
async fn test_budget_exceeds_truncates() {
    let tmp = tempdir().unwrap();
    let task_dir = tmp.path().join("tasks/01-01-test");
    tokio::fs::create_dir_all(&task_dir).await.unwrap();
    // 写 10 个文件引用
    let mut jsonl = String::new();
    for i in 0..10 {
        jsonl.push_str(&format!(r#"{{"file": "f{i}.md", "reason": "f{i}"}}"#));
        jsonl.push('\n');
        tokio::fs::write(tmp.path().join(format!("f{i}.md")),
            "x".repeat(10_000)).await.unwrap();  // 10KB each
    }
    tokio::fs::write(task_dir.join("implement.jsonl"), jsonl).await.unwrap();

    let injector = SakuraContextInjector {
        budget: InjectionBudget {
            max_tokens: 5000,  // 只够装 ~2 文件
            overflow_strategy: OverflowStrategy::TruncateTail,
            ..Default::default()
        },
        ..default_injector()
    };
    let result = injector.inject(&test_ctx(&task_dir, tmp.path())).await.unwrap().unwrap();
    // 只包含前 2 个文件
    assert!(result.contains("f0.md"));
    assert!(result.contains("f1.md"));
    assert!(!result.contains("f9.md"));
}
```

## 15. 本文档位置

- **上游调用**:agent loop(01-agent-loop.md)
- **Hook 集成**:09-plugins-skills.md(统一 RustHook trait)
- **流水线使用**:07-multi-agent.md + 15-fusion-design.md
- **配置**:11-cli-config.md(InjectionBudget 配置)
- **运行时不变量**:00 §14(通过 HookEffect::RewriteInvocation 影响 tool 参数)

---

下一份文档(`05-permissions.md`)定义权限管道,含 DelegatedCapability 的评估。
