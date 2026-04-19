# 09. Sakura Code · 插件、Skill、Slash Command、Hook

本文档规定第三方能力如何扩展 Sakura Code。五种扩展面,各司其职:

| 扩展点 | 作者 | 加载时机 | 运行位置 | 主要职责 |
|--------|------|---------|----------|---------|
| **Plugin** | 第三方 | 启动时 | WASM sandbox 或 MCP 进程 | 打包多个扩展(tool/skill/hook/agent) |
| **Skill** | 用户/第三方 | 按需注入 | 进 system prompt | 给 AI 提示特定技巧 |
| **Slash Command** | 用户 | 用户键入时 | 展开为 prompt 或触发脚本 | 快捷入口 |
| **Hook** | 用户/系统 | 生命周期点 | `RustHook` trait 或外部命令 | 行为改写(ContextInjector/Verifier 是这里的特化) |
| **Agent Definition** | 用户/系统 | PipelineEngine spawn 时 | 流水线内部 | 给 phase 提供 persona + 工具权限 |

**本次修订要点**(回应审查 §10):

- **五种扩展点各有表格,边界清晰**(上表)。
- **Skill 注入走 `system_prefix_overlay`**(§2.4):`SessionState` 有明确字段承接,不空指向。
- **AgentDefinition 的错误类型独立**(§8.2):`AgentDefinitionError`,不跨 crate 污染 `PluginError`。
- **resolve_command_path 只看 `.sakura/commands/`**(§8.6):多平台兼容通过 `sakura migrate-trellis` / `sakura claude-compat` 在安装时完成。
- **ContextInjector / Verifier 统一为 `RustHook` trait**(§10):不是独立 trait。

---

## 1. Plugin 系统

### 1.1 Plugin Manifest

```toml
# plugins/my-plugin/plugin.toml

[metadata]
name = "my-plugin"
version = "0.1.0"
description = "..."
author = "..."

[[tools]]
name = "my_tool"
type = "wasm"
path = "tools/my_tool.wasm"

[[skills]]
name = "my_skill"
path = "skills/my_skill.md"

[[slash_commands]]
name = "my-cmd"
path = "commands/my-cmd.md"

[[hooks]]
event = "PostToolUse"
matcher = "Write"
command = "commands/on-write.sh"

[[agents]]              # Agent 定义
name = "reviewer"
path = "agents/reviewer.md"
```

### 1.2 Plugin Loader

```rust
pub struct PluginLoader {
    search_paths: Vec<PathBuf>,
    wasm_engine: Arc<wasmtime::Engine>,
}

impl PluginLoader {
    pub async fn load(&self, path: &Path) -> Result<Plugin, PluginError> {
        let manifest_content = tokio::fs::read_to_string(path.join("plugin.toml")).await?;
        let manifest: PluginManifest = toml::from_str(&manifest_content)
            .map_err(|e| PluginError::Manifest(e.to_string()))?;

        let mut plugin = Plugin::new(manifest);

        for tool_def in &plugin.manifest.tools {
            let tool = self.load_tool(path, tool_def).await?;
            plugin.tools.push(tool);
        }

        for skill_def in &plugin.manifest.skills {
            let skill = Skill::load(&path.join(&skill_def.path)).await
                .map_err(|e| PluginError::Skill(e.to_string()))?;
            plugin.skills.push(skill);
        }

        for cmd_def in &plugin.manifest.slash_commands {
            let cmd = SlashCommand::load(&path.join(&cmd_def.path)).await
                .map_err(|e| PluginError::SlashCommand(e.to_string()))?;
            plugin.commands.push(cmd);
        }

        for hook_def in &plugin.manifest.hooks {
            plugin.hooks.push(hook_def.clone());
        }

        for agent_def in &plugin.manifest.agents {
            let agent = AgentDefinition::load(&path.join(&agent_def.path)).await
                .map_err(|e| PluginError::AgentDefinition(e.to_string()))?;
            plugin.agents.push(agent);
        }

        Ok(plugin)
    }
}

#[derive(thiserror::Error, Debug)]
pub enum PluginError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("manifest: {0}")]
    Manifest(String),
    #[error("wasm: {0}")]
    Wasm(String),
    #[error("skill load: {0}")]
    Skill(String),
    #[error("slash command load: {0}")]
    SlashCommand(String),
    #[error("hook load: {0}")]
    Hook(String),
    #[error("agent definition load: {0}")]
    AgentDefinition(String),
}
```

### 1.3 WASM Tool

```rust
pub struct WasmTool {
    engine: Arc<wasmtime::Engine>,
    module: wasmtime::Module,
    meta: WasmToolMeta,
}

#[async_trait]
impl Tool for WasmTool {
    fn name(&self) -> &str { &self.meta.name }
    fn schema(&self) -> Value { self.meta.schema.clone() }
    fn description(&self) -> &str { &self.meta.description }
    fn concurrency(&self) -> ConcurrencyHint { self.meta.concurrency }
    fn side_effects(&self) -> SideEffects { self.meta.side_effects.clone() }
    fn resource_key(&self, args: &Value) -> Option<ResourceKey> {
        self.meta.resource_key_template.as_ref().and_then(|t| t.apply(args))
    }
    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let mut store = wasmtime::Store::new(&self.engine, WasmHostContext::new(ctx));
        // ... wasmtime instantiation, call `run(args) -> Result<ToolResult>`
        Ok(ToolResult::Text("wasm stub".into()))
    }
}
```

## 2. Skill 系统

### 2.1 Skill 格式

```markdown
---
name: refactor-helper
description: Helps refactor code
when: match(["refactor", "clean up", "rewrite"])
allowed_tools: [Read, Edit, Write]
---

# Refactor Helper

When refactoring:
1. Read the original file
2. Identify the refactoring goal
3. Apply small incremental changes
4. Run tests after each change
```

### 2.2 Skill 加载

```rust
pub struct Skill {
    pub name: String,
    pub description: String,
    pub frontmatter: SkillFrontmatter,
    pub body: String,
    pub path: PathBuf,
}

pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
    pub when: Option<Matcher>,
    pub allowed_tools: Option<Vec<String>>,
    pub model_role: Option<ModelRole>,
}

pub enum Matcher {
    Match(Vec<String>),
    Regex(String),
    All,
}

#[derive(thiserror::Error, Debug)]
pub enum SkillError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("frontmatter parse: {0}")]
    Frontmatter(String),
    #[error("yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),
}
```

### 2.3 SkillLoader

```rust
pub struct SkillLoader {
    skills: Arc<RwLock<BTreeMap<String, Arc<Skill>>>>,
    watchers: Vec<notify::RecommendedWatcher>,
}

impl SkillLoader {
    pub fn new(paths: Vec<PathBuf>) -> Result<Self, SkillError> {
        let skills = Arc::new(RwLock::new(BTreeMap::new()));
        // scan paths, watch for changes
        Ok(Self { skills, watchers: vec![] })
    }

    pub fn find_matching(&self, user_input: &str) -> Vec<Arc<Skill>> {
        self.skills.read().values()
            .filter(|s| s.matches(user_input))
            .cloned()
            .collect()
    }
}
```

### 2.4 Skill 注入(走 `system_prefix_overlay`)

`SessionState.system_prefix_overlay: Vec<SkillOverlay>`(见 01 §3.3)是 skill 注入的目标字段。Agent loop 在 `submit_message` 时:

```rust
impl QueryEngine {
    async fn apply_matching_skills(&self, prompt: &UserPrompt) -> Result<(), AgentError> {
        let matches = self.skills.find_matching(&prompt.text());
        let mut state = self.state.lock().await;
        for skill in matches {
            if !state.system_prefix_overlay.iter().any(|o| o.skill_name == skill.name) {
                state.system_prefix_overlay.push(SkillOverlay {
                    skill_name: skill.name.clone(),
                    content: skill.body.clone(),
                    enabled_at: std::time::Instant::now(),
                });
            }
        }
        Ok(())
    }
}
```

`PreApiPipeline::InjectSystemPass` 读 `system_prefix_overlay` 并拼到 system prompt 里。这样就不用去改不存在的 `state.system_prefix` 字段了(原设计的 bug)。

## 3. Slash Command

### 3.1 格式

```markdown
---
name: finish-work
description: Checklist before committing
---

# Finish Work

Run through this checklist:
1. git status — anything uncommitted?
2. Run lint
3. Run typecheck
4. Run tests
5. Update CHANGELOG.md if user-facing
```

### 3.2 执行

用户输入 `/finish-work` 后:

```rust
let cmd = self.slash_registry.get("finish-work")?;
// 把 cmd.body 当作新 user prompt 送给 agent
let expanded_prompt = UserPrompt::text(cmd.body.clone());
```

或者 slash command 可以是**动作型**:

```markdown
---
name: start
type: action
action: "sakura start .sakura/tasks/$ARGS"
---
```

用户输入 `/start 02-03-user-auth` → 执行 `sakura start .sakura/tasks/02-03-user-auth`。

## 4. Hook 系统(统一 RustHook)

### 4.1 HookEventKind

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookEventKind {
    PreToolUse,
    PostToolUse,
    PreCompact,
    SessionStart,
    SessionEnd,
    Stop,
    SubagentStop,
    UserPromptSubmit,
}
```

### 4.2 HookEvent 与 HookEffect

```rust
pub enum HookEvent<'a> {
    PreToolUse {
        invocation: &'a ToolInvocation,
        pipeline_ctx: Option<&'a PipelineContext>,
        project_root: &'a Path,
    },
    PostToolUse {
        invocation: &'a ToolInvocation,
        result: &'a ToolResult,
        pipeline_ctx: Option<&'a PipelineContext>,
    },
    SessionStart {
        pipeline_ctx: Option<&'a PipelineContext>,
    },
    SessionEnd {
        summary: &'a SessionSummary,
    },
    SubagentStop {
        agent_role: AgentRole,
        task_dir: &'a Path,
        worktree: &'a Path,
        last_assistant_message: &'a str,
        pipeline_ctx: Option<&'a PipelineContext>,
    },
    UserPromptSubmit {
        prompt: &'a UserPrompt,
    },
    // ... 其他
}

#[derive(Debug, Clone)]
pub enum HookEffect {
    ObserveOnly,
    RewriteInvocation(ToolInvocation),
    RequestPhaseAdvance(PhaseAdvanceRequest),
    EmitObservation(PhaseObservation),
    Block(String),
}

pub struct PhaseAdvanceRequest {
    pub task_dir: PathBuf,
    pub new_phase: Phase,
    pub reason: AdvanceReason,
}

pub enum AdvanceReason {
    SubagentInvoked(AgentRole),
    UserCommand,
    ScriptPhaseCompleted,
}

pub enum PhaseObservation {
    RalphMaxReached,
    MemoryLoaded(String),
    SessionStartContext(String),
}
```

**关键约束**:`HookEffect` 没有直接调用 `TaskStore::update` 的能力。Hook 只能**观察**或**请求**。Phase 写是 PipelineEngine 的独占。

### 4.3 HookRegistry

```rust
pub struct HookRegistry {
    shell_hooks: Vec<ShellHookDef>,
    rust_hooks: Vec<Arc<dyn RustHook>>,
    state: Arc<HookState>,
    audit: Arc<Audit>,
    classifier: Arc<BashClassifier>,
    last_hook_id: Arc<RwLock<Option<String>>>,
}

#[async_trait]
pub trait RustHook: Send + Sync {
    fn name(&self) -> &str;
    fn events(&self) -> &'static [HookEventKind];
    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError>;
}

impl HookRegistry {
    pub async fn on_pre_tool_use(
        &self, invocation: &ToolInvocation, pipeline_ctx: Option<&PipelineContext>,
    ) -> Result<HookEffect, HookError> {
        let event = HookEvent::PreToolUse {
            invocation,
            pipeline_ctx,
            project_root: &self.project_root,
        };
        let mut aggregate = HookEffect::ObserveOnly;
        // Shell hook 先跑(外部命令)
        for sh in &self.shell_hooks {
            if sh.matches(HookEventKind::PreToolUse, invocation) {
                let sh_effect = self.run_shell_hook(sh, &event).await?;
                aggregate = combine_effects(aggregate, sh_effect);
                if matches!(aggregate, HookEffect::Block(_)) { return Ok(aggregate); }
            }
        }
        // Rust hook 按注册顺序跑
        for hook in &self.rust_hooks {
            if hook.events().contains(&HookEventKind::PreToolUse) {
                *self.last_hook_id.write().await = Some(hook.name().to_string());
                let effect = hook.handle(event.clone()).await?;
                aggregate = combine_effects(aggregate, effect);
                if matches!(aggregate, HookEffect::Block(_)) { return Ok(aggregate); }
            }
        }
        Ok(aggregate)
    }

    pub async fn after_modify(
        &self, original: &ToolInvocation, modified: &ToolInvocation,
    ) -> Result<(), HookError> {
        // 二次分类 + 双审计(见 05 §6.3)
        let orig_class = self.classifier.classify(original).unwrap_or(RiskClass::ReadOnly);
        let new_class = self.classifier.classify(modified).unwrap_or(RiskClass::ReadOnly);
        if risk_rank(&new_class) > risk_rank(&orig_class) {
            tracing::warn!(?orig_class, ?new_class, "hook elevated risk");
        }
        self.audit.record(AuditRecord {
            timestamp: chrono::Utc::now(),
            event: AuditEvent::HookModified {
                original_args_hash: sha256_hex(&serde_json::to_vec(&original.args).unwrap_or_default()),
                modified_args_hash: sha256_hex(&serde_json::to_vec(&modified.args).unwrap_or_default()),
                original_class: orig_class,
                new_class,
                hook_id: self.last_hook_id.read().await.clone().unwrap_or_default(),
            },
            // ...
            session_id: SessionId::new(),
            agent_id: None,
            tool_name: modified.name.clone(),
            decision: PermissionDecision::Allow { reason: "hook modify".into() },
            resolver: "hook".into(),
            user_prompt: false,
        }).await?;
        Ok(())
    }
}

fn combine_effects(a: HookEffect, b: HookEffect) -> HookEffect {
    // 优先级:Block > Rewrite > Request > Emit > Observe
    use HookEffect::*;
    match (a, b) {
        (Block(r), _) | (_, Block(r)) => Block(r),
        (RewriteInvocation(_), RewriteInvocation(b)) => RewriteInvocation(b),  // 后者覆盖
        (RewriteInvocation(inv), _) | (_, RewriteInvocation(inv)) => RewriteInvocation(inv),
        (RequestPhaseAdvance(_), RequestPhaseAdvance(b)) => RequestPhaseAdvance(b),
        (RequestPhaseAdvance(r), _) | (_, RequestPhaseAdvance(r)) => RequestPhaseAdvance(r),
        (EmitObservation(_), EmitObservation(b)) => EmitObservation(b),
        (EmitObservation(o), _) | (_, EmitObservation(o)) => EmitObservation(o),
        _ => ObserveOnly,
    }
}
```

### 4.4 Shell Hook

```toml
# .sakura/settings.toml

[[hooks]]
event = "PreToolUse"
matcher = "Write"
command = "echo 'Writing file...' >&2"

[[hooks]]
event = "SessionStart"
command = "python3 .sakura/hooks/session-start.py"
trusted = true
```

Shell hook 通过 stdin 拿到 JSON 格式的 HookEvent,stdout 返回 HookEffect 的 JSON。

## 5. Output Style

```markdown
---
name: concise
description: Very short responses
---

When replying:
- No pleasantries
- No explanation of what you're about to do
- Just do it and report result
- Max 3 sentences
```

OutputStyle 是特殊的 system-prompt 附加,由用户选择(`/output-style concise`)。内部也走 `system_prefix_overlay`。

## 6. ClaudeCompat 加载器

Sakura 启动时读 `.sakura/skills/` 等。对 `.claude/skills/`,**不在运行时读**(见 00 §4.8);迁移路径是 `sakura claude-compat`。

```rust
impl SkillLoader {
    pub fn default_paths(project_root: &Path) -> Vec<PathBuf> {
        vec![
            dirs::home_dir().unwrap().join(".sakura/skills"),
            project_root.join(".sakura/skills"),
            // 注意:.claude/skills/ 不在默认路径,由 sakura claude-compat 迁移
        ]
    }
}
```

## 7. Marketplace

```bash
sakura plugin install sakura-plugins/react-helper
sakura plugin list
sakura plugin remove react-helper
sakura plugin update --all
```

## 8. Agent 定义

流水线中每个 phase 对应一个 AgentRole,具体如何实现这个 role 的 prompt 和工具权限,是通过 **Agent Definition** 声明的。

### 8.1 格式

```markdown
<!-- .sakura/agents/implement.md -->
---
name: implement
description: Implement features according to specs
model_role: implement
tools: [Read, Edit, Write, Bash, Glob, Grep, Task]
permission_mode: default
---

# Implement Agent

You are the Implement Agent in the Sakura multi-agent pipeline.
...
```

Codex 风格(.toml)也兼容:

```toml
# .sakura/agents/implement.toml

[metadata]
name = "implement"
description = "Implement features"
model_role = "implement"
tools = ["Read", "Edit", "Write", "Bash"]

[prompt]
file = "implement.prompt.md"
```

### 8.2 AgentDefinition(独立错误类型)

```rust
// crates/sakura-agent/src/definition.rs(在 sakura-agent,不在 sakura-plugin)

pub struct AgentDefinition {
    pub name: String,
    pub description: String,
    pub model_role: ModelRole,
    pub tools: Option<BTreeSet<String>>,
    pub permission_mode: PermissionMode,
    pub system_prompt: String,
    pub path: PathBuf,
}

/// ★ 独立错误类型,不污染 PluginError。
#[derive(thiserror::Error, Debug)]
pub enum AgentDefinitionError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("yaml frontmatter: {0}")]
    Yaml(String),
    #[error("toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unknown format: {0}")]
    UnknownFormat(PathBuf),
    #[error("missing frontmatter in: {0}")]
    MissingFrontmatter(PathBuf),
}

impl AgentDefinition {
    pub async fn load(path: &Path) -> Result<Self, AgentDefinitionError> {
        let content = tokio::fs::read_to_string(path).await?;
        let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        match extension {
            "md" => Self::parse_markdown(&content, path.to_owned()),
            "toml" => Self::parse_toml(&content, path.to_owned()),
            _ => Err(AgentDefinitionError::UnknownFormat(path.to_owned())),
        }
    }

    fn parse_markdown(content: &str, path: PathBuf) -> Result<Self, AgentDefinitionError> {
        let (frontmatter, body) = parse_frontmatter(content)
            .ok_or_else(|| AgentDefinitionError::MissingFrontmatter(path.clone()))?;
        let fm: AgentFrontmatter = serde_yaml::from_str(&frontmatter)
            .map_err(|e| AgentDefinitionError::Yaml(e.to_string()))?;
        Ok(Self {
            name: fm.name,
            description: fm.description,
            model_role: fm.model_role.unwrap_or(ModelRole::Main),
            tools: fm.tools.map(|v| v.into_iter().collect()),
            permission_mode: fm.permission_mode.unwrap_or(PermissionMode::Default),
            system_prompt: body.to_string(),
            path,
        })
    }

    fn parse_toml(content: &str, path: PathBuf) -> Result<Self, AgentDefinitionError> {
        #[derive(Deserialize)]
        struct TomlForm {
            metadata: AgentMetadata,
            prompt: PromptRef,
        }
        #[derive(Deserialize)]
        struct AgentMetadata {
            name: String,
            description: String,
            model_role: Option<ModelRole>,
            tools: Option<Vec<String>>,
            permission_mode: Option<PermissionMode>,
        }
        #[derive(Deserialize)]
        struct PromptRef { file: String }

        let t: TomlForm = toml::from_str(content)?;
        let prompt_path = path.parent().unwrap().join(&t.prompt.file);
        let body = std::fs::read_to_string(&prompt_path)?;

        Ok(Self {
            name: t.metadata.name,
            description: t.metadata.description,
            model_role: t.metadata.model_role.unwrap_or(ModelRole::Main),
            tools: t.metadata.tools.map(|v| v.into_iter().collect()),
            permission_mode: t.metadata.permission_mode.unwrap_or(PermissionMode::Default),
            system_prompt: body,
            path,
        })
    }
}

#[derive(Deserialize)]
struct AgentFrontmatter {
    name: String,
    description: String,
    model_role: Option<ModelRole>,
    tools: Option<Vec<String>>,
    permission_mode: Option<PermissionMode>,
}
```

### 8.3 AgentRegistry

```rust
pub struct AgentRegistry {
    definitions: BTreeMap<String, Arc<AgentDefinition>>,
    paths: Vec<PathBuf>,
}

impl AgentRegistry {
    pub async fn load(paths: Vec<PathBuf>) -> Result<Self, AgentDefinitionError> {
        let mut definitions = BTreeMap::new();
        for dir in &paths {
            if !dir.is_dir() { continue; }
            let mut entries = tokio::fs::read_dir(dir).await?;
            while let Some(entry) = entries.next_entry().await? {
                let path = entry.path();
                if matches!(path.extension().and_then(|s| s.to_str()), Some("md") | Some("toml")) {
                    match AgentDefinition::load(&path).await {
                        Ok(def) => { definitions.insert(def.name.clone(), Arc::new(def)); }
                        Err(e) => tracing::warn!(path = %path.display(), ?e, "skipping agent definition"),
                    }
                }
            }
        }
        Ok(Self { definitions, paths })
    }

    pub fn get(&self, name: &str) -> Option<Arc<AgentDefinition>> {
        self.definitions.get(name).cloned()
    }
}
```

### 8.4 默认路径(只看 .sakura/)

```rust
impl AgentRegistry {
    pub fn default_paths(project_root: &Path) -> Vec<PathBuf> {
        vec![
            dirs::home_dir().unwrap().join(".sakura/agents"),
            project_root.join(".sakura/agents"),
        ]
    }
}
```

迁移路径:

```bash
sakura claude-compat        # 打印迁移清单
sakura claude-compat --apply # 把 .claude/agents/ 复制到 .sakura/agents/
```

### 8.5 流水线使用

```rust
impl PipelineEngine {
    async fn prepare_context(&self, role: AgentRole) -> Result<AgentContext, PipelineError> {
        let agent_name = role.canonical_name();
        let def = self.agent_registry.get(agent_name)
            .ok_or(PipelineError::AgentFactory(format!("no agent definition for {agent_name}")))?;

        let manifest = ContextManifest::load_strict(&self.task_dir, agent_name).await?;
        let files = self.read_manifest_files(&manifest).await?;

        Ok(AgentContext {
            task_dir: self.task_dir.clone(),
            worktree_path: self.worktree.path.clone(),
            phase: role.primary_phase(),
            prd_content: self.read_prd().await?,
            injected_files: files,
            prompt: def.system_prompt.clone(),
        })
    }
}
```

### 8.6 Slash Command 路径抽象

**修订(审查 §10.4 的回应)**:运行时只看 `.sakura/commands/`。多平台兼容在**迁移阶段**完成。

```rust
// crates/sakura-hook/src/command_path.rs

pub fn resolve_command_path(project_root: &Path, name: &str) -> Option<PathBuf> {
    let p = project_root.join(format!(".sakura/commands/{name}.md"));
    p.is_file().then_some(p)
}

/// 迁移路径:从 .claude/ / .trellis/ / .cursor/ 复制到 .sakura/commands/
pub async fn migrate_from_platforms(project_root: &Path) -> Result<MigrationReport, MigrationError> {
    let candidates = vec![
        project_root.join(".claude/commands"),
        project_root.join(".claude/commands/trellis"),
        project_root.join(".cursor/commands"),
        project_root.join(".codex/skills"),
    ];
    let dest = project_root.join(".sakura/commands");
    tokio::fs::create_dir_all(&dest).await?;

    let mut report = MigrationReport::default();
    for src_dir in candidates {
        if !src_dir.is_dir() { continue; }
        let mut entries = tokio::fs::read_dir(&src_dir).await?;
        while let Some(e) = entries.next_entry().await? {
            // 规范化名字(trellis-前缀去掉等)
            let normalized_name = normalize_command_name(e.file_name().to_string_lossy().as_ref());
            let dest_path = dest.join(&normalized_name);
            if !dest_path.exists() {
                tokio::fs::copy(e.path(), &dest_path).await?;
                report.copied.push((e.path(), dest_path));
            } else {
                report.skipped.push(e.path());
            }
        }
    }
    Ok(report)
}
```

运行时代码不再硬编码各种平台路径。

## 9. Hook 配置格式

### 9.1 Claude 兼容(只在迁移时读)

```json
// .claude/settings.json(Sakura 运行时不读,只用 sakura claude-compat 迁移)
{
  "hooks": {
    "PreToolUse": [...]
  }
}
```

### 9.2 Sakura 原生(推荐)

```toml
# .sakura/settings.toml

[[hooks]]
event = "PreToolUse"
matcher = { tool = "Task" }
type = "shell"
command = "python3 .sakura/hooks/inject-subagent-context.py"
timeout_secs = 30

[[hooks]]
event = "SubagentStop"
matcher = { agent_role = "check" }
type = "shell"
command = "python3 .sakura/hooks/ralph-loop.py"

# ★ 内置 Rust hook(不需要外部脚本)
[[hooks.rust]]
type = "context_injector"
impl = "sakura"

[[hooks.rust]]
type = "subagent_stop_verifier"
impl = "ralph"
config = { max_iterations = 5 }

[[hooks.rust]]
type = "memory_injector"
impl = "default"
```

## 10. ContextInjector 和 Verifier(统一为 RustHook impl)

**审查 §10.5 的核心回应**:不再是独立 trait,都是 `RustHook` 的 impl。

### 10.1 SakuraContextInjector as RustHook

见 04 §12.5 的完整实现。简化:

```rust
pub struct SakuraContextInjector {
    pub task_store: Arc<dyn TaskStore>,
    pub file_reader: Arc<dyn FileReader>,
    pub budget: InjectionBudget,
    pub token_counter: Arc<dyn TokenCounter>,
}

#[async_trait]
impl RustHook for SakuraContextInjector {
    fn name(&self) -> &str { "sakura.context_injector" }
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::PreToolUse]
    }
    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        // ...(见 04 §12.5)
        Ok(HookEffect::ObserveOnly)
    }
}
```

### 10.2 RalphVerifier as RustHook

见 07 §9 的实现。简化:

```rust
pub struct RalphVerifier {
    pub worktree_config: WorktreeConfig,
    pub task_store: Arc<dyn TaskStore>,
    pub max_iterations: u32,
}

#[async_trait]
impl RustHook for RalphVerifier {
    fn name(&self) -> &str { "sakura.ralph_verifier" }
    fn events(&self) -> &'static [HookEventKind] {
        &[HookEventKind::SubagentStop]
    }
    async fn handle(&self, event: HookEvent<'_>) -> Result<HookEffect, HookError> {
        let HookEvent::SubagentStop { agent_role, task_dir, worktree, last_assistant_message, pipeline_ctx } = event else {
            return Ok(HookEffect::ObserveOnly);
        };
        if agent_role != AgentRole::Check {
            return Ok(HookEffect::ObserveOnly);
        }
        let phase = pipeline_ctx.map(|c| c.phase).unwrap_or(Phase::Check);
        let iteration = self.task_store.get_ralph_iteration(task_dir).await?;
        if iteration >= self.max_iterations {
            return Ok(HookEffect::EmitObservation(PhaseObservation::RalphMaxReached));
        }
        let (passed, msg) = self.run_verify_commands(worktree, phase).await?;
        if passed {
            self.task_store.reset_ralph_iteration(task_dir).await?;
            Ok(HookEffect::ObserveOnly)
        } else {
            self.task_store.increment_ralph_iteration(task_dir).await?;
            Ok(HookEffect::Block(format!(
                "iteration {}/{}: verification failed\n{msg}",
                iteration + 1, self.max_iterations
            )))
        }
    }
}
```

### 10.3 为什么统一 RustHook?

审查 §10.5 指出双轨(ContextInjector/Verifier 作为独立 trait + RustHook 并行)会分裂。修订后好处:

1. **单一机制,单一注册点**:`HookRegistry` 只管 `Vec<Arc<dyn RustHook>>`。
2. **HookOutcome 富化,覆盖所有场景**:`ObserveOnly/Block/RewriteInvocation/RequestPhaseAdvance/EmitObservation`——每种 effect 都有明确语义。
3. **测试简单**:mock `HookEvent`,断言 `HookEffect`。
4. **加新种类不需要新 trait**:如果未来想加 "PhaseEntryNotification",只是一个新 `HookEffect` variant,不是新 trait。

## 11. 测试

```rust
#[tokio::test]
async fn test_agent_definition_load_md() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("implement.md");
    tokio::fs::write(&path, r#"---
name: implement
description: Do it
model_role: implement
tools: [Read, Edit]
---

# Implement Agent
..."#).await.unwrap();

    let def = AgentDefinition::load(&path).await.unwrap();
    assert_eq!(def.name, "implement");
    assert_eq!(def.model_role, ModelRole::Implement);
}

#[tokio::test]
async fn test_skill_injection_via_overlay() {
    let skill_loader = SkillLoader::new(vec![skill_dir()]).unwrap();
    let engine = test_engine_with_skills(skill_loader);
    engine.submit_message(UserPrompt::text("refactor this")).await.unwrap();

    let state = engine.state().lock().await;
    assert!(state.system_prefix_overlay.iter().any(|o| o.skill_name == "refactor-helper"));
}

#[tokio::test]
async fn test_rust_hook_unified_trait() {
    let injector = SakuraContextInjector::new_for_test();
    let verifier = RalphVerifier::new_for_test();

    // 两者都实现 RustHook
    let _: &dyn RustHook = &injector;
    let _: &dyn RustHook = &verifier;

    // 都能注册到同一个 registry
    let registry = HookRegistryBuilder::new()
        .add_rust(Arc::new(injector))
        .add_rust(Arc::new(verifier))
        .build();
    assert_eq!(registry.rust_hook_count(), 2);
}
```

## 12. 本文档位置

- **上游使用**:tool 系统(03-tool-system.md)、agent loop(01-agent-loop.md)
- **流水线相关**:07-multi-agent.md
- **配置**:11-cli-config.md
- **ContextInjector 细节**:04-context-management.md §12
- **运行时不变量**:00 §14(HookEffect 是核心不变量之一)

---

下一份文档(`10-tui.md`)定义 TUI,含事件协议对齐、脏检测重绘、Registry 事件驱动。
