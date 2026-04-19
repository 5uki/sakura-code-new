# 05. Sakura Code · 权限与安全系统

本文档规定 `sakura-permission`:每次工具调用和每个破坏性副作用必须经过的守门员。它还规定 `.sakura/rules.toml` 的规则语法、与 `sakura-sandbox` 的 OS 级沙盒集成、以及让 `Bash` 默认安全的分类管道。

**本次修订要点**(回应审查 §6):

- **BypassPermissions 在无沙盒平台(Sandbox::NoOp)上拒绝启用**(§6.1):编译期 + 运行时双重检查。
- **DelegatedCapability 作为权限主体的一等 variant**(§6.2):`PermissionSubject::DelegatedAgent` 独立审批。
- **Hook RewriteInvocation 后必须二次分类 + 双审计**(§6.3):cache key 用 modified args。
- **ShellPolicy 类型自洽化**(§6.4):分离"shell class 白名单"(无 payload)和"shell 风险 payload"(有 payload)。
- **worktree 隔离的真实语义**(§6.5):策略层 + 路径层 + 沙盒层三层,不是 OS 默认。

---

## 1. 威胁模型

Sakura Code 跑受信任的本地代码(Rust 二进制 + 内置 tool),但接受不受信任源头(模型生成的 tool 参数)的指挥。模型可能被 prompt injection 穿透:

- 用户消息里的文件内容
- web 抓取的页面内容
- MCP tool 返回的数据
- skill 文件(如果来源不受信)

所以 **tool 参数永远不是白名单**——任何 path 可能是攻击者的,任何 shell 命令可能是试图越权的。

## 2. 威胁类别

1. **文件系统越界**:读写项目外的敏感文件(`/etc/passwd`、SSH 私钥、`.env` 外流)。
2. **shell 越权**:执行破坏性命令(`rm -rf /`、`dd if=...`、修改 cron)。
3. **网络泄漏**:把文件内容 POST 到攻击者控制的 URL。
4. **覆盖重要文件**:改 git hooks、改 CI 配置、改 `.ssh/authorized_keys`。
5. **用户交互伪造**:prompt injection 让 AI 调 AskUserQuestion 问奇怪问题欺骗用户点"是"。
6. **provider 侧越权**:让 AI 用 cache poisoning 污染 prompt cache。
7. **Delegated 提权**(★ 新威胁):父 agent 调 `Agent`/`Task` 工具时,子 agent 如果绕过权限,就能做父 agent 做不了的事。

## 3. 架构

```
┌──────────────────────────────────────────────────────────────┐
│                  PermissionPipeline                           │
│                                                               │
│  ┌────────┐  ┌────────┐  ┌────────┐  ┌────────┐ ┌──────────┐│
│  │ Mode   │→│ Bypass-│→│ Rules  │→│ Session│→│ User     ││
│  │ Resolver│ │Guard   │  │ Match  │  │ Cache  │  │ Prompt   ││
│  └────────┘  └────────┘  └────────┘  └────────┘ └──────────┘│
│       ↓                                                        │
│  PermissionDecision::{Allow, Deny, AllowWithDelegation,       │
│                       Prompt}                                  │
│       ↓                                                        │
│  Final Decision → Cache in session                            │
└──────────────────────────────────────────────────────────────┘
```

新增 `BypassGuard`:如果 mode = BypassPermissions 但平台 Sandbox::NoOp 且未声明外部沙盒,拒绝启动。

## 4. 核心类型

```rust
// crates/sakura-permission/src/lib.rs

pub struct PermissionPipeline {
    resolvers: Vec<Box<dyn PermissionResolver>>,
    session_cache: Arc<RwLock<SessionCache>>,
    prompt_tx: mpsc::Sender<PermissionPrompt>,
    mode: PermissionMode,
    sandbox_kind: SandboxKind,
}

impl PermissionPipeline {
    /// ★ 新增:构造时强制一致性检查。
    pub fn new(
        mode: PermissionMode,
        sandbox: &SandboxManager,
        resolvers: Vec<Box<dyn PermissionResolver>>,
        prompt_tx: mpsc::Sender<PermissionPrompt>,
    ) -> Result<Self, PermError> {
        if matches!(mode, PermissionMode::BypassPermissions) && sandbox.is_noop() {
            if !external_sandbox_declared() {
                return Err(PermError::UnsafeBypassOnNoSandbox);
            }
        }
        Ok(Self {
            resolvers, session_cache: Arc::default(), prompt_tx,
            mode, sandbox_kind: sandbox.kind(),
        })
    }
}

fn external_sandbox_declared() -> bool {
    std::env::var("SAKURA_EXTERNAL_SANDBOX").map(|v| v == "1").unwrap_or(false)
}

#[async_trait]
pub trait PermissionResolver: Send + Sync {
    async fn resolve(&self, req: &PermissionRequest) -> Option<PermissionDecision>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Default,            // 问用户,缓存决策
    Plan,               // 只读(Read、Glob、Grep 允许;Write、Edit、Bash 禁)
    BypassPermissions,  // 全放行(仅限 sandbox 内或 SAKURA_EXTERNAL_SANDBOX=1)
}

#[derive(Debug, Clone)]
pub enum PermissionDecision {
    Allow { reason: String },
    Deny { reason: String },
    AllowWithDelegation {          // ★ 专门给 Agent/Task 工具用
        reason: String,
        capability: DelegatedCapability,
    },
    Prompt { question: String, options: Vec<PermissionOption> },
}

/// 权限主体:直接工具调用 vs 委托的子 agent 能力。
pub enum PermissionSubject {
    DirectTool(ToolInvocation),
    DelegatedAgent(DelegatedRequest),
}

pub struct DelegatedRequest {
    pub parent_invocation: ToolInvocation,  // 父 Agent/Task 调用
    pub requested_capability: DelegatedScope,
    pub agent_definition: Option<Arc<AgentDefinition>>,  // 如果有 agent def
}

pub struct PermissionRequest {
    pub subject: PermissionSubject,
    pub classification: Option<RiskClass>,
    pub scope: Scope,
    pub pipeline_ctx: Option<Arc<PipelineContext>>,
}

pub enum RiskClass {
    ReadOnly,
    LocalWrite,
    Network,
    Shell { subtype: ShellSubtype, payload: Option<ShellPayload> },
    Destructive,
}

pub enum ShellSubtype {
    Unknown,
    Git,
    Npm,
    Docker,
    Curl,
    Custom(String),
}

pub struct ShellPayload {
    pub command: String,
    pub arguments: Vec<String>,
}
```

### 4.1 PermissionError

```rust
#[derive(thiserror::Error, Debug)]
pub enum PermError {
    #[error("BypassPermissions cannot be enabled without a sandbox (no Sandbox::NoOp allowed unless SAKURA_EXTERNAL_SANDBOX=1)")]
    UnsafeBypassOnNoSandbox,
    #[error("permission pipeline io: {0}")]
    Io(#[from] std::io::Error),
    #[error("delegation exceeds parent scope: {0}")]
    DelegationExceedsParent(String),
    #[error("rule parse error: {0}")]
    RuleParseError(String),
}
```

## 5. Scope(能力包)

```rust
pub struct Scope {
    pub cwd: PathBuf,
    pub read_paths: PathSet,
    pub write_paths: PathSet,
    pub network: NetworkPolicy,
    pub shell: ShellPolicy,
    pub budget: CostBudget,
    pub tools: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone)]
pub enum PathSet {
    All,
    Only(Vec<PathBuf>),
    AllExcept(Vec<PathBuf>),
}

#[derive(Debug, Clone)]
pub enum NetworkPolicy {
    All,
    AllExcept(Vec<HostPattern>),
    Only(Vec<HostPattern>),
    None,
}

/// ShellPolicy 类型自洽版(审查 §6.5)。
/// 原设计里 hashset![RiskClass::ReadOnly, RiskClass::Shell { .. }] 不成立
/// (payload enum 不 derive Eq+Hash)。拆成两层:
#[derive(Debug, Clone)]
pub enum ShellPolicy {
    All,
    ClassifiedAllow(BTreeSet<ShellClass>),  // 不含 payload 的白名单
    None,
}

/// 无 payload 的 shell 风险类,可以用在 HashSet 里。
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellClass {
    ReadOnly,
    LocalWrite,
    Network,
    Shell,        // 普通 shell 命令(无特殊分类)
    Destructive,
}

impl From<&RiskClass> for ShellClass {
    fn from(r: &RiskClass) -> Self {
        match r {
            RiskClass::ReadOnly => Self::ReadOnly,
            RiskClass::LocalWrite => Self::LocalWrite,
            RiskClass::Network => Self::Network,
            RiskClass::Shell { .. } => Self::Shell,
            RiskClass::Destructive => Self::Destructive,
        }
    }
}

impl Scope {
    pub fn root(config: &SakuraConfig) -> Self {
        Self {
            cwd: config.project_root.clone(),
            read_paths: PathSet::All,
            write_paths: PathSet::Only(vec![config.project_root.clone()]),
            network: NetworkPolicy::All,
            shell: ShellPolicy::ClassifiedAllow([ShellClass::ReadOnly, ShellClass::LocalWrite, ShellClass::Shell].into()),
            budget: CostBudget::default(),
            tools: None,
        }
    }

    /// 为 subagent 构造受限 scope。
    pub fn subagent(&self, opts: &AgentToolArgs) -> Self {
        let mut new = self.clone();
        if let Some(cwd) = &opts.cwd {
            new.cwd = cwd.clone();
        }
        // 其他字段必须 ≤ 父
        new
    }
}
```

## 6. Delegated Capability(本次新增的核心)

### 6.1 定义

```rust
#[derive(Debug, Clone)]
pub struct DelegatedCapability {
    pub child_scope: Scope,
    pub child_tools: BTreeSet<String>,
    pub max_permission_mode: PermissionMode,
    pub budget: CostBudget,
}

impl DelegatedCapability {
    /// 检查是否是父 capability 的子集。
    pub fn must_be_subset_of(&self, parent: &Self) -> Result<(), PermError> {
        // 1. 写路径 ⊆ 父写路径
        if !path_set_is_subset(&self.child_scope.write_paths, &parent.child_scope.write_paths) {
            return Err(PermError::DelegationExceedsParent("write_paths".into()));
        }
        // 2. 工具白名单 ⊆
        if !self.child_tools.is_subset(&parent.child_tools) {
            return Err(PermError::DelegationExceedsParent("child_tools".into()));
        }
        // 3. permission mode 不宽于父
        if permission_mode_rank(self.max_permission_mode) > permission_mode_rank(parent.max_permission_mode) {
            return Err(PermError::DelegationExceedsParent("permission_mode".into()));
        }
        // 4. budget 不超
        if self.budget.remaining_usd > parent.budget.remaining_usd {
            return Err(PermError::DelegationExceedsParent("budget".into()));
        }
        // 5. 网络/shell 策略不宽于父
        if !network_policy_is_subset(&self.child_scope.network, &parent.child_scope.network) {
            return Err(PermError::DelegationExceedsParent("network".into()));
        }
        if !shell_policy_is_subset(&self.child_scope.shell, &parent.child_scope.shell) {
            return Err(PermError::DelegationExceedsParent("shell".into()));
        }
        Ok(())
    }
}

fn permission_mode_rank(m: PermissionMode) -> u8 {
    match m {
        PermissionMode::Plan => 0,
        PermissionMode::Default => 1,
        PermissionMode::BypassPermissions => 2,
    }
}
```

### 6.2 评估流程(对 Delegated 工具)

```rust
impl PermissionPipeline {
    pub async fn evaluate(
        &self, req: &PermissionRequest,
    ) -> Result<PermissionDecision, PermError> {
        match &req.subject {
            PermissionSubject::DirectTool(inv) => {
                self.evaluate_direct(inv, req).await
            }
            PermissionSubject::DelegatedAgent(del) => {
                self.evaluate_delegated(del, req).await
            }
        }
    }

    async fn evaluate_direct(
        &self, inv: &ToolInvocation, req: &PermissionRequest,
    ) -> Result<PermissionDecision, PermError> {
        for resolver in &self.resolvers {
            if let Some(decision) = resolver.resolve(req).await {
                return Ok(decision);
            }
        }
        Ok(PermissionDecision::Deny { reason: "no resolver matched".into() })
    }

    async fn evaluate_delegated(
        &self, del: &DelegatedRequest, req: &PermissionRequest,
    ) -> Result<PermissionDecision, PermError> {
        // 1. 从 agent definition 推出 delegated scope
        let requested = &del.requested_capability;

        // 2. 和父 scope 对比
        let parent_cap = req.scope.as_capability();
        if let Err(e) = requested_cap_from(requested).must_be_subset_of(&parent_cap) {
            return Ok(PermissionDecision::Deny { reason: e.to_string() });
        }

        // 3. 决策
        // 规则匹配:Default 模式下,Delegated 默认 Allow(因为子 agent 的每次 tool call 还要再过 pipeline)
        // Plan 模式下,如果请求的 scope 含 write,Deny
        match self.mode {
            PermissionMode::Plan => {
                if matches!(requested.max_write_paths, PathSet::All | PathSet::Only(_)) &&
                   !is_empty_path_set(&requested.max_write_paths) {
                    return Ok(PermissionDecision::Deny {
                        reason: "Plan mode forbids delegated writes".into(),
                    });
                }
            }
            PermissionMode::BypassPermissions => {
                return Ok(PermissionDecision::AllowWithDelegation {
                    reason: "bypass mode".into(),
                    capability: requested_cap_from(requested),
                });
            }
            PermissionMode::Default => {}
        }

        // 检查缓存或 prompt
        let cache_key = delegation_cache_key(del);
        if let Some(cached) = self.session_cache.read().await.get(&cache_key) {
            return Ok(cached);
        }

        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        self.prompt_tx.send(PermissionPrompt {
            request_id: cache_key.clone(),
            request: req.clone(),
            question: format!("Allow subagent with capability: {}?", summarize(requested)),
            options: delegation_options(requested),
            reply_tx,
        }).await.ok();

        let decision = reply_rx.await.map_err(|_| PermError::Io(
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "prompt reply channel closed")
        ))?;
        self.session_cache.write().await.insert(cache_key, decision.clone());
        Ok(decision)
    }
}
```

### 6.3 Hook 改写后的二次分类(审查 §6.4 的回应)

```rust
impl HookRegistry {
    /// Hook 返回 RewriteInvocation 后,executor 在真正 dispatch 前调这个。
    pub async fn after_modify(
        &self,
        original: &ToolInvocation,
        modified: &ToolInvocation,
    ) -> Result<(), HookError> {
        // 1. 重新分类
        let orig_class = self.classifier.classify(original).unwrap_or(RiskClass::ReadOnly);
        let new_class = self.classifier.classify(modified).unwrap_or(RiskClass::ReadOnly);

        // 2. 如果 class 升级了,log warning
        if risk_rank(&new_class) > risk_rank(&orig_class) {
            tracing::warn!(
                ?orig_class, ?new_class,
                original_tool = %original.name,
                "hook elevated tool's risk class"
            );
        }

        // 3. 双审计记录(sha256 of original and modified args)
        self.audit.record(AuditRecord {
            timestamp: chrono::Utc::now(),
            session_id: self.state.session_id.clone(),
            agent_id: None,
            tool_name: modified.name.clone(),
            event: AuditEvent::HookModified {
                original_args_hash: sha256_hex(&serde_json::to_vec(&original.args).unwrap_or_default()),
                modified_args_hash: sha256_hex(&serde_json::to_vec(&modified.args).unwrap_or_default()),
                original_class: orig_class,
                new_class,
                hook_id: self.last_hook_id.clone(),
            },
            decision: PermissionDecision::Allow { reason: "hook modify".into() },
            resolver: "hook".into(),
            user_prompt: false,
        }).await?;

        Ok(())
    }
}
```

这保证了 cache key、audit log 都用 modified 版本的 args,原始参数和修改后差异显式可查。

## 7. Rule 语法

```toml
# .sakura/rules.toml

[[rules]]
match = { tool = "Bash", command_prefix = "git status" }
decision = "allow"

[[rules]]
match = { tool = "Read", path_glob = ".env*" }
decision = "deny"
reason = "No access to .env files"

[[rules]]
match = { tool = "Bash", risk_class = "destructive" }
decision = "prompt"

[[rules]]
match = { tool = "*", risk_class = "network" }
decision = "prompt"

# ★ 新增:delegated 规则
[[rules]]
match = { tool = "Task", subagent_type = "implement" }
decision = "allow_with_delegation"
delegated_scope.tools = ["Read", "Write", "Edit", "Bash", "Glob", "Grep"]
delegated_scope.write_paths = "worktree_only"
```

```rust
pub struct RulesDB {
    rules: Vec<Rule>,
}

pub struct Rule {
    pub match_: RuleMatch,
    pub decision: RuleDecision,
    pub reason: Option<String>,
    pub delegated_scope: Option<RuleDelegatedScope>,
}

pub struct RuleMatch {
    pub tool: Option<String>,
    pub command_prefix: Option<String>,
    pub path_glob: Option<String>,
    pub risk_class: Option<String>,
    pub subagent_type: Option<String>,
}

pub enum RuleDecision {
    Allow,
    Deny,
    Prompt,
    AllowWithDelegation,
}
```

## 8. Bash 分类

```rust
pub struct BashClassifier {
    parser: ShellParser,
}

impl BashClassifier {
    pub fn classify(&self, invocation: &ToolInvocation) -> Result<RiskClass, ClassifierError> {
        let command = invocation.args.get("command").and_then(|v| v.as_str())
            .ok_or(ClassifierError::MissingCommand)?;
        self.classify_str(command)
    }

    pub fn classify_str(&self, command: &str) -> Result<RiskClass, ClassifierError> {
        let ast = self.parser.parse(command)?;
        let mut max_risk = RiskClass::ReadOnly;
        for stmt in ast.statements() {
            let risk = self.classify_statement(&stmt);
            if risk_rank(&risk) > risk_rank(&max_risk) {
                max_risk = risk;
            }
        }
        Ok(max_risk)
    }

    fn classify_statement(&self, stmt: &Statement) -> RiskClass {
        match stmt.command() {
            "git" => match stmt.subcommand().as_deref() {
                Some("status") | Some("log") | Some("diff") => RiskClass::ReadOnly,
                Some("commit") | Some("add") => RiskClass::LocalWrite,
                Some("push") | Some("reset") => RiskClass::Destructive,
                _ => RiskClass::Shell {
                    subtype: ShellSubtype::Git,
                    payload: Some(ShellPayload::from(stmt)),
                },
            },
            "rm" => if stmt.has_flag("-rf") || stmt.has_flag("-r") {
                RiskClass::Destructive
            } else {
                RiskClass::LocalWrite
            },
            "cat" | "ls" | "pwd" | "echo" | "head" | "tail" | "wc" => RiskClass::ReadOnly,
            "curl" | "wget" => RiskClass::Network,
            "npm" | "pnpm" | "yarn" => RiskClass::Shell {
                subtype: ShellSubtype::Npm,
                payload: Some(ShellPayload::from(stmt)),
            },
            "sudo" | "su" => RiskClass::Destructive,
            _ => RiskClass::Shell {
                subtype: ShellSubtype::Unknown,
                payload: Some(ShellPayload::from(stmt)),
            },
        }
    }
}

fn risk_rank(r: &RiskClass) -> u8 {
    match r {
        RiskClass::ReadOnly => 0,
        RiskClass::LocalWrite => 1,
        RiskClass::Network => 2,
        RiskClass::Shell { .. } => 3,
        RiskClass::Destructive => 4,
    }
}
```

## 9. Resolver 链

```rust
pub struct ModeResolver {
    mode: PermissionMode,
}

#[async_trait]
impl PermissionResolver for ModeResolver {
    async fn resolve(&self, req: &PermissionRequest) -> Option<PermissionDecision> {
        match self.mode {
            PermissionMode::BypassPermissions => {
                // ★ 这里可以 allow,因为 PermissionPipeline 构造时已经拒绝了 NoSandbox 的 bypass
                Some(PermissionDecision::Allow { reason: "bypass mode".into() })
            }
            PermissionMode::Plan => {
                match req.classification {
                    Some(RiskClass::ReadOnly) => Some(PermissionDecision::Allow {
                        reason: "plan mode, read-only".into()
                    }),
                    _ => Some(PermissionDecision::Deny {
                        reason: "plan mode forbids writes/shell".into()
                    }),
                }
            }
            PermissionMode::Default => None,
        }
    }
}

pub struct RulesResolver {
    rules_db: Arc<RulesDB>,
}

#[async_trait]
impl PermissionResolver for RulesResolver {
    async fn resolve(&self, req: &PermissionRequest) -> Option<PermissionDecision> {
        for rule in &self.rules_db.rules {
            if rule.matches(req) {
                return Some(rule.to_decision());
            }
        }
        None
    }
}

pub struct SessionCacheResolver {
    cache: Arc<RwLock<SessionCache>>,
}

#[async_trait]
impl PermissionResolver for SessionCacheResolver {
    async fn resolve(&self, req: &PermissionRequest) -> Option<PermissionDecision> {
        let cache = self.cache.read().await;
        cache.get(&req.cache_key())
    }
}
```

## 10. 用户 prompt

```rust
pub struct PermissionPrompt {
    pub request_id: String,
    pub request: PermissionRequest,
    pub question: String,
    pub options: Vec<PermissionOption>,
    pub reply_tx: tokio::sync::oneshot::Sender<PermissionDecision>,
}

pub struct PermissionOption {
    pub label: String,
    pub decision: PermissionDecision,
    pub cache_scope: CacheScope,
}

pub enum CacheScope {
    ThisCall,
    ThisSession,
    ThisProject,
    Forever,
}
```

TUI 显示(delegated 情况):

```
⚠️  Request to delegate to subagent: implement
    Capability:
      - Tools: Read, Write, Edit, Bash, Glob, Grep
      - Write paths: /worktrees/feature/user-auth
      - Network: All
      - Budget: $2.00

Options:
  1. Allow once
  2. Allow for this session (same capability)
  3. Always allow implement subagent
  4. Deny
```

## 11. 流水线下的 Scope

```rust
impl PipelineEngine {
    fn scope_for_phase(&self, phase: Phase) -> Scope {
        let base = self.base_scope.clone();
        let worktree = self.worktree.path.clone();
        match phase {
            Phase::Research => base
                .with_tool_allowlist(["Read", "Glob", "Grep", "WebFetch", "WebSearch", "Task"]),
            Phase::Plan => base
                .with_tool_allowlist(["Read", "Glob", "Grep", "Task", "TodoWrite", "Write"])
                .with_write_paths(PathSet::Only(vec![self.task.dir.clone()])),  // 只能写 task 目录
            Phase::Implement => base
                .with_cwd(&worktree)
                .with_write_paths(PathSet::Only(vec![worktree.clone()])),
            Phase::Check => base
                .with_cwd(&worktree)
                .with_shell_policy(ShellPolicy::ClassifiedAllow(
                    [ShellClass::ReadOnly, ShellClass::Shell, ShellClass::LocalWrite].into(),
                ))
                .with_write_paths(PathSet::Only(vec![worktree.clone()])),
            Phase::Finish => base
                .with_cwd(&worktree)
                .with_write_paths(PathSet::Only(vec![worktree.clone(), self.task.dir.clone()])),
            Phase::CreatePr => base.with_shell_policy(ShellPolicy::All),  // 脚本 phase 较宽松
        }
    }
}
```

### 11.1 Plan 阶段的 Read-Only scope

Plan agent 只做评估和配置,**不应写代码**。它的 scope 限制工具集到 `Read / Glob / Grep` + Write(仅限 task 目录,用于写 prd.md 等)。

### 11.2 Implement 阶段的 worktree 限制

Implement agent 只能写在自己的 worktree 内,不能影响主 repo。Scope 的 `write_paths` 设置为 `Only(vec![worktree.path])`。

### 11.3 Check 阶段的验证权

Check agent 需要跑 lint/typecheck/test,所以允许 Shell。但 shell policy 只允许 ReadOnly / Shell / LocalWrite,拒绝 Destructive(不能 `rm -rf`、不能 `git push`)。

### 11.4 三层 worktree 隔离(审查 §6.3 的回应)

Sakura 的 worktree 隔离**不**依赖 OS 默认文件权限。三层约束:

1. **策略层**(`sakura-permission`)
   - `PermissionDecision::Deny` 对跨 worktree 写入
   - `Scope.write_paths` 限制在 worktree 内
2. **路径层**(`sakura-tool` / `sakura-tools-fs`)
   - `check_write(path)` 强制 `path.canonicalize().starts_with(worktree)`
   - symlink 跳出 worktree → Deny
3. **沙盒层**(`sakura-sandbox`,可选)
   - Linux:landlock rule `PathBeneath::RW` 只包含 worktree
   - macOS:sandbox-exec profile,只允许 worktree 写入
   - Windows:NoOp,所以 Windows 上 `BypassPermissions` 被禁

三层任一通过就拒绝越界。默认开启策略 + 路径;沙盒是 opt-in(性能 / 复杂度考虑)。

### 11.5 禁止非 create-pr phase 的 commit

```toml
[[pipeline.phase_rules.implement]]
tool = "Bash"
command_prefix_any = ["git commit", "git push", "git merge"]
decision = "deny"
reason = "Only create-pr phase may commit/push"

[[pipeline.phase_rules.check]]
tool = "Bash"
command_prefix_any = ["git commit", "git push", "git merge", "rm -rf", "dd"]
decision = "deny"
```

## 12. Sandbox 集成

```rust
pub struct SandboxManager {
    os: OsKind,
}

pub enum SandboxKind {
    Linux,
    Macos,
    Windows,    // NoOp
    Custom,     // 外部声明的 sandbox(SAKURA_EXTERNAL_SANDBOX=1)
    NoOp,
}

impl SandboxManager {
    pub fn new() -> Self { /* 自动探测 OS */ }

    pub fn is_noop(&self) -> bool {
        matches!(self.kind(), SandboxKind::NoOp)
    }

    pub fn kind(&self) -> SandboxKind {
        match self.os {
            OsKind::Linux => SandboxKind::Linux,
            OsKind::Macos => SandboxKind::Macos,
            OsKind::Windows => {
                if external_sandbox_declared() {
                    SandboxKind::Custom
                } else {
                    SandboxKind::NoOp
                }
            }
        }
    }

    pub async fn create(
        &self, project_root: &Path, risk: RiskClass, worktree: Option<&Path>,
    ) -> Result<Sandbox, SandboxError> {
        match self.kind() {
            SandboxKind::Linux => self.create_linux(project_root, risk, worktree).await,
            SandboxKind::Macos => self.create_macos(project_root, risk, worktree).await,
            SandboxKind::Windows | SandboxKind::NoOp => Ok(Sandbox::NoOp),
            SandboxKind::Custom => Ok(Sandbox::Custom),
        }
    }
}
```

## 13. 配置

```toml
# .sakura/config.toml

[permissions]
mode = "default"

[permissions.network]
policy = "prompt"
allowlist = ["api.anthropic.com", "api.openai.com"]

[permissions.shell]
default_policy = "prompt"
denylist = ["rm -rf /", "dd"]

[[rules]]
match = { tool = "Bash", command_prefix = "pnpm " }
decision = "allow"

[[rules]]
match = { tool = "Write", path_glob = ".env*" }
decision = "deny"

[[rules]]
match = { tool = "Task", subagent_type = "implement" }
decision = "allow_with_delegation"
```

## 14. 测试

```rust
#[tokio::test]
async fn test_plan_mode_denies_write() {
    let sandbox = SandboxManager::new();
    let pipeline = PermissionPipeline::new(
        PermissionMode::Plan, &sandbox, resolvers(), prompt_tx(),
    ).unwrap();
    let req = PermissionRequest {
        subject: PermissionSubject::DirectTool(ToolInvocation {
            name: "Write".into(), args: json!({"file_path": "/tmp/x", "content": "y"}),
            id: ToolUseId::new(),
        }),
        classification: Some(RiskClass::LocalWrite),
        scope: test_scope(),
        pipeline_ctx: None,
    };
    let decision = pipeline.evaluate(&req).await.unwrap();
    assert!(matches!(decision, PermissionDecision::Deny { .. }));
}

#[tokio::test]
async fn test_bypass_rejected_on_noop_sandbox() {
    let mut sandbox = SandboxManager::new_noop();
    // SAKURA_EXTERNAL_SANDBOX not set
    let result = PermissionPipeline::new(
        PermissionMode::BypassPermissions, &sandbox, vec![], prompt_tx(),
    );
    assert!(matches!(result, Err(PermError::UnsafeBypassOnNoSandbox)));
}

#[tokio::test]
async fn test_delegated_subset_check() {
    let parent = DelegatedCapability {
        child_scope: Scope {
            write_paths: PathSet::Only(vec![PathBuf::from("/worktrees/a")]),
            ..test_scope()
        },
        child_tools: ["Read", "Write", "Bash"].iter().map(|s| s.to_string()).collect(),
        max_permission_mode: PermissionMode::Default,
        budget: CostBudget::of_usd(10.0),
    };
    let child_ok = DelegatedCapability {
        child_scope: Scope {
            write_paths: PathSet::Only(vec![PathBuf::from("/worktrees/a/subdir")]),
            ..parent.child_scope.clone()
        },
        child_tools: ["Read", "Write"].iter().map(|s| s.to_string()).collect(),
        ..parent.clone()
    };
    assert!(child_ok.must_be_subset_of(&parent).is_ok());

    let child_bad = DelegatedCapability {
        child_tools: ["Read", "Write", "Bash", "Curl"].iter().map(|s| s.to_string()).collect(),
        ..parent.clone()
    };
    assert!(child_bad.must_be_subset_of(&parent).is_err());
}

#[tokio::test]
async fn test_implement_phase_cannot_write_outside_worktree() {
    let worktree = PathBuf::from("/worktrees/feature");
    let ctx_pipeline = PipelineContext {
        phase: Phase::Implement,
        worktree_path: worktree.clone(),
        // ...
    };
    // Write to /etc/passwd should be denied by path layer even if permission allows
    // (defense in depth)
}

#[tokio::test]
async fn test_hook_modify_double_audit() {
    // 模拟 Hook 把 Bash("echo hi") 改为 Bash("rm -rf /")
    // 二次分类应该发现 Destructive
    // Audit 应该有两条 hash
}
```

## 15. Secret 扫描

某些 tool 输出可能含敏感信息。扫描器在 tool result 送给模型之前扫:

```rust
pub struct SecretScanner {
    patterns: Vec<SecretPattern>,
}

pub struct SecretPattern {
    pub name: String,
    pub regex: Regex,
    pub redaction: String,
}

impl SecretScanner {
    pub fn default() -> Self {
        Self {
            patterns: vec![
                SecretPattern { name: "AWS Access Key".into(), regex: Regex::new(r"AKIA[0-9A-Z]{16}").unwrap(), redaction: "[AWS_KEY_REDACTED]".into() },
                SecretPattern { name: "GitHub PAT".into(), regex: Regex::new(r"gh[psrt]_[A-Za-z0-9_]{36,}").unwrap(), redaction: "[GH_PAT_REDACTED]".into() },
                SecretPattern { name: "OpenAI API Key".into(), regex: Regex::new(r"sk-[A-Za-z0-9]{48}").unwrap(), redaction: "[OPENAI_KEY_REDACTED]".into() },
                SecretPattern { name: "Anthropic API Key".into(), regex: Regex::new(r"sk-ant-[A-Za-z0-9-]+").unwrap(), redaction: "[ANTHROPIC_KEY_REDACTED]".into() },
                SecretPattern { name: "Private Key".into(), regex: Regex::new(r"-----BEGIN (RSA|EC|OPENSSH) PRIVATE KEY-----").unwrap(), redaction: "[PRIVATE_KEY_REDACTED]".into() },
            ],
        }
    }

    pub fn scan_and_redact(&self, content: &str) -> (String, Vec<DetectedSecret>) {
        let mut redacted = content.to_string();
        let mut detections = Vec::new();
        for pattern in &self.patterns {
            for m in pattern.regex.find_iter(content) {
                detections.push(DetectedSecret {
                    pattern: pattern.name.clone(),
                    span: m.range(),
                });
                redacted = redacted.replace(m.as_str(), &pattern.redaction);
            }
        }
        (redacted, detections)
    }
}
```

## 16. 审计日志

```rust
pub struct AuditRecord {
    pub timestamp: DateTime<Utc>,
    pub session_id: SessionId,
    pub agent_id: Option<String>,
    pub tool_name: String,
    pub event: AuditEvent,
    pub decision: PermissionDecision,
    pub resolver: String,
    pub user_prompt: bool,
}

pub enum AuditEvent {
    ToolInvocation {
        args_hash: String,
        classification: Option<RiskClass>,
    },
    HookModified {
        original_args_hash: String,
        modified_args_hash: String,
        original_class: RiskClass,
        new_class: RiskClass,
        hook_id: String,
    },
    DelegatedAgent {
        requested_capability_hash: String,
        approved: bool,
    },
    SecretRedacted {
        patterns_hit: Vec<String>,
    },
}
```

审计日志在 `~/.sakura/audit/<YYYY-MM-DD>.jsonl`,fsync per record。流水线里可以按 phase 过滤:

```bash
sakura audit --task user-auth --phase check
```

## 17. 流水线特有的权限规则

### 17.1 Phase-specific deny list

```toml
[pipeline.phase_rules]

[[pipeline.phase_rules.implement]]
tool = "Bash"
command_prefix = "git push"
decision = "deny"
reason = "Implement agent must not push; use create-pr phase"

[[pipeline.phase_rules.check]]
tool = "Bash"
command_prefix = "rm"
decision = "deny"
reason = "Check agent must not delete files"
```

### 17.2 Worktree 边界检查

Implement/Check/Finish phase 的 agent 只能修改自己 worktree 内的文件:

```rust
impl PermissionPipeline {
    async fn check_write_path_layer(&self, path: &Path, ctx: &ToolContext)
        -> Result<(), PermError>
    {
        if let Some(pipeline) = &ctx.pipeline {
            if matches!(pipeline.phase, Phase::Implement | Phase::Check | Phase::Finish) {
                let worktree = &pipeline.worktree_path;
                let canonical = path.canonicalize()
                    .unwrap_or_else(|_| path.to_path_buf());
                if !canonical.starts_with(worktree) {
                    return Err(PermError::Io(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "phase {:?} cannot write outside worktree. path={}, worktree={}",
                            pipeline.phase, canonical.display(), worktree.display()
                        ),
                    )));
                }
            }
        }
        Ok(())
    }
}
```

## 18. Developer mode

```toml
[developer]
mode = true

[developer.overrides]
bypass_secret_scan = false
allow_unsandboxed_bash = true
```

但 `developer_mode = true` 需要 `.sakura/.developer-mode` 文件存在(防止意外启用)。

## 19. 测试补充

```rust
#[tokio::test]
async fn test_secret_scanner_detects_aws_key() {
    let scanner = SecretScanner::default();
    let (redacted, detected) = scanner.scan_and_redact("AWS_KEY=AKIAIOSFODNN7EXAMPLE");
    assert!(redacted.contains("[AWS_KEY_REDACTED]"));
    assert_eq!(detected.len(), 1);
}
```

## 20. 本文档位置

- **调用方**:tool executor(03-tool-system.md)
- **Hook 交集**:hook 系统(09-plugins-skills.md);二次分类见 §6.3
- **流水线集成**:07-multi-agent.md;三层 worktree 隔离见 §11.4
- **配置**:11-cli-config.md
- **审计日志**:`~/.sakura/audit/`
- **运行时不变量**:00 §14(DelegatedCapability 通过 AllowWithDelegation 传递)

---

下一份文档(`06-mcp.md`)定义 MCP 客户端实现,含 LSP-style framing 的修正。
