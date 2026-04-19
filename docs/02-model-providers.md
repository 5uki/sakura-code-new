# 02. Sakura Code · 模型 Provider

本文档规定 `sakura-provider`(核心 trait)和各适配器 crate(`sakura-provider-anthropic`、`-openai`、`-gemini`、`-ollama`、`-openrouter`)。目标是一个干净的抽象层,让单一 agent loop 能和 5 种截然不同的 API 对话,而不让 provider 特定代码泄露到 loop 里;同时让用户能以"用 Opus 做规划、GPT-5 做实现、Haiku 做摘要"作为一行配置改动。

**本次修订要点**:

- **扩 trait 支持 structured output**(第 2 节):`complete_structured<T>()` 默认通过 `chat()` 实现,`AiPlanAgent` 等不再"偷 API"。
- **新增 `ModelRole::Finish`**(第 4.1 节):Finish phase 不再和 Verify 共享模型槽。
- **双层 token 计数**(第 2 节):`estimate_tokens` 便宜用于预算,`enforced_limit_tokens` 保守用于 prompt-too-long 预检。
- **role_routes 并发可见性**(第 11 节):用 `arc-swap` 的 RCU 语义,读无锁,写原子。
- **ChatEvent::Error 双层错误通道**(第 3.2 节):明确"流外 err"和"流内 err"的语义边界。
- **融合要点**:本文档在原设计基础上把 **role-based 路由** 提升为一等公民。Trellis 在 Python 层通过 config.yaml 读 role→model 映射,Sakura 在类型系统里把它固化到 `ModelRoleMap` 和 `ProviderRegistry::resolve_for_role`——流水线的每个 phase 靠这个机制自动选对应模型。

---

## 1. 设计需求

源自总览:

- **Provider 无关核心**。agent loop 不知道自己在和 Anthropic、OpenAI、Google 还是 Ollama 对话。
- **能力协商**。有些 provider 支持 prompt cache、有些支持扩展 thinking、有些支持 structured output。loop 问,不假设。
- **多 provider 路由**。loop 按角色(`plan`、`main`、`implement`、`verify`、`finish`)每轮解析到具体 provider。
- **fallback 链**。可恢复失败时换 model、清理消息、重试。
- **流式优先**。每个 provider 产出 `Stream<Item = ChatEvent>`;无阻塞 API。
- **诚实的 token 计数**。每个 provider 报告 `Usage`;不报的用 tokenizer 估算(估算只做预算,不做硬决策)。
- **成本跟踪**。每个模型有定价表,loop 把 tokens × price,支持 per-role / per-phase 聚合。
- **Structured output**。plan agent 等需要结构化返回,必须有稳定的 API 而不是偷 complete_structured。

具体**非**需求:

- 不实现自己的推理引擎。
- 不暴露 provider 特定参数到高层(如 Anthropic 的 `system` 格式)——靠能力协商统一。
- 不做自动成本优化(但提供能力,用户或 skill 可以用)。
- 不做 provider rate-limit 预测(rate-limit 错误出现后才反应,不预先限流)。

## 2. 核心 trait

```rust
// crates/sakura-provider/src/lib.rs

use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;
use serde::de::DeserializeOwned;

/// 模型 provider 的核心抽象。
#[async_trait]
pub trait ModelProvider: Send + Sync {
    /// 唯一 ID,如 "anthropic"、"openai"、"ollama"。
    fn id(&self) -> &str;

    /// 列出 provider 支持的模型(从 API 拉或从静态表)。
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError>;

    /// 给定 model 名称,返回它的能力描述。
    fn capabilities(&self, model: &str) -> ModelCapabilities;

    /// 发送 chat 请求,返回事件流。
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = ChatEvent> + Send>>, ProviderError>;

    /// fallback 前清理消息中的 provider 特定字段。
    fn scrub_for_fallback(&self, messages: &mut [Message]);

    /// Token 计数(近似估算,便宜快)。用于**预算估算**,不用于硬决策。
    fn estimate_tokens(&self, messages: &[Message]) -> Result<u64, ProviderError>;

    /// 严格 token 限制检查(可能调 provider API 或精确 tokenizer)。
    /// 用于**是否 prompt too long 的硬决策**。
    /// 默认实现 fallback 到 estimate_tokens + 10% 安全系数。
    async fn enforced_limit_tokens(&self, messages: &[Message]) -> Result<u64, ProviderError> {
        let est = self.estimate_tokens(messages)?;
        Ok((est as f64 * 1.10).ceil() as u64)
    }

    /// 结构化输出(给 plan agent、verdict 判定等用)。
    /// 默认实现通过 chat() + response_format=json 走。
    /// Provider 可覆写走更高效路径(如 OpenAI 的 tools/function call 模式)。
    async fn complete_structured<T: DeserializeOwned + Send + 'static>(
        &self,
        prompt: &str,
        schema: &schemars::schema::RootSchema,
        model: &str,
    ) -> Result<T, ProviderError> {
        let req = ChatRequest {
            model: model.to_string(),
            messages: vec![Message::User(UserMessage::text(prompt))],
            system: None,
            tools: vec![],
            max_output_tokens: 4096,
            temperature: Some(0.2),  // 结构化输出需要低温度
            top_p: None,
            stop_sequences: vec![],
            thinking: ThinkingConfig::default(),
            cache_control: CacheControl::default(),
            response_format: Some(ResponseFormat::JsonSchema(serde_json::to_value(schema)?)),
            extra: serde_json::Value::Null,
        };
        let mut stream = self.chat(req).await?;
        let mut text = String::new();
        while let Some(event) = stream.next().await {
            if let ChatEvent::TextDelta { delta, .. } = event {
                text.push_str(&delta);
            }
        }
        // 裁掉 markdown code fence(LLM 经常多加)
        let text = strip_json_fence(&text);
        serde_json::from_str(&text).map_err(|e| ProviderError::InvalidResponse(format!("structured output: {e}")))
    }
}

fn strip_json_fence(s: &str) -> &str {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("```json") {
        return rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    if let Some(rest) = s.strip_prefix("```") {
        return rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    s
}
```

**设计决策(审查 §3.1 的回应)**:

- `complete_structured` **是** trait 方法,不是客户端侧 helper。这让 `AiPlanAgent::evaluate` 只写:
  ```rust
  let verdict: RequirementVerdict = self.provider
      .complete_structured(&prompt, &schema_for!(RequirementVerdict), &self.model).await?;
  ```
  不再调不存在的 API。
- 默认实现不强制 provider 优化;高流量 provider(Anthropic、OpenAI)可以覆写走更快的路径。

### 2.1 辅助类型

```rust
/// 模型元信息。
pub struct ModelInfo {
    pub id: String,                  // "claude-opus-4-7"
    pub display_name: String,        // "Claude Opus 4.7"
    pub context_window: u32,         // 200000
    pub max_output: u32,             // 64000
    pub capabilities: ModelCapabilities,
    pub price_per_million: Pricing,
}

/// 模型能力的类型化表达。
#[derive(Debug, Clone, Default)]
pub struct ModelCapabilities {
    pub tool_use: bool,
    pub vision: bool,
    pub audio_input: bool,
    pub audio_output: bool,
    pub thinking: ThinkingSupport,
    pub cache_control: bool,
    pub json_mode: bool,
    pub json_schema_mode: bool,        // ★ 新增:能否 enforce JSON Schema
    pub max_thinking_budget: Option<u32>,
    pub supports_stop_sequences: bool,
    pub web_search_builtin: bool,
    pub parallel_tool_calls: bool,
    pub structured_output: bool,       // ★ 新增:是否原生支持 structured output
}

#[derive(Debug, Clone, Default)]
pub enum ThinkingSupport {
    #[default]
    None,
    Toggle,
    Budgeted(u32),
}

pub struct Pricing {
    pub input: f64,
    pub output: f64,
    pub cached: f64,
    pub cache_creation: f64,
}
```

## 3. 核心数据类型

### 3.1 ChatRequest

```rust
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub system: Option<String>,
    pub tools: Vec<ToolSpec>,
    pub max_output_tokens: u32,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub stop_sequences: Vec<String>,
    pub thinking: ThinkingConfig,
    pub cache_control: CacheControl,
    pub response_format: Option<ResponseFormat>,
    pub extra: serde_json::Value,
}

pub struct ThinkingConfig {
    pub enabled: bool,
    pub budget: Option<u32>,
}

pub struct CacheControl {
    pub breakpoints: Vec<MessageIdx>,
    pub ttl: CacheTtl,
}

pub enum CacheTtl {
    Default,        // Anthropic 默认 5 分钟
    OneHour,
}

pub enum ResponseFormat {
    Text,
    Json,
    JsonSchema(serde_json::Value),
}
```

### 3.2 ChatEvent(两层错误通道的明确定义)

```rust
/// provider 返回的流事件(provider-agnostic 格式)。
pub enum ChatEvent {
    MessageStart { id: MessageId, role: Role },
    TextDelta { delta: String, content_block_idx: u32 },
    Thinking { delta: String },
    ToolUseStart { id: ToolUseId, name: String, args: serde_json::Value },
    ToolUseDelta { id: ToolUseId, args_delta: String },
    ToolUseEnd { id: ToolUseId },
    MessageStop { stop_reason: StopReason, usage: Usage },
    CacheHit { tokens: u64 },
    CacheWrite { tokens: u64 },
    Error(ProviderError),    // ★ 流内错误:已经开始有 output 但中途失败
}
```

**两层错误通道的语义边界**(审查 §3.3 的回应):

| 错误位置 | 产生时机 | 谁处理 | 处理方式 |
|---------|---------|--------|----------|
| `Result<Stream, ProviderError>` 的 Err | 请求连接/认证阶段就失败 | `RecoveryPipeline::recover_pre_stream` | 整个请求 abort 或换 provider |
| `ChatEvent::Error(ProviderError)` | stream 中途(比如 rate limit 打断) | `RecoveryPipeline::recover_in_stream` | 保留已 received 的 text,尝试从中断处续或重试 |

明确分工:前一种错误永远不进 stream;后一种错误**必须**被 multiplexer 消费并传给 recovery 层。原 01 §6.2 的全量映射表保证 multiplexer 覆盖所有 variant。

```rust
pub enum StopReason {
    EndTurn,
    MaxTokens,
    ToolUse,
    StopSequence(String),
    ContentFilter,
    Other(String),
}

pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cache_creation_tokens: u64,
    pub thinking_tokens: u64,
}
```

## 4. Provider 注册表

`ProviderRegistry` 是 agent loop 和 provider 之间的唯一接触点。

```rust
// crates/sakura-provider/src/registry.rs

use arc_swap::ArcSwap;
use std::sync::Arc;

pub struct ProviderRegistry {
    providers: BTreeMap<String, Arc<dyn ModelProvider>>,
    // ★ 用 ArcSwap 支持运行时 /model 命令修改,读无锁
    role_routes: Arc<ArcSwap<ModelRoleMap>>,
    fallback_order: Vec<ModelId>,
    pricing_table: PricingTable,
}

pub type ModelId = String;

pub struct ResolvedModel {
    pub provider: Arc<dyn ModelProvider>,
    pub model: String,
    pub model_id: ModelId,
}

impl ProviderRegistry {
    pub fn new(initial_routes: ModelRoleMap) -> Self {
        Self {
            providers: BTreeMap::new(),
            role_routes: Arc::new(ArcSwap::from_pointee(initial_routes)),
            fallback_order: Vec::new(),
            pricing_table: PricingTable::default(),
        }
    }

    pub fn register(&mut self, provider: Arc<dyn ModelProvider>) -> Result<(), RegistryError> {
        let id = provider.id().to_string();
        if self.providers.contains_key(&id) {
            return Err(RegistryError::DuplicateProvider(id));
        }
        self.providers.insert(id, provider);
        Ok(())
    }

    /// ★ 快照读。读无锁,turn 内部稳定。
    pub fn role_routes_snapshot(&self) -> Arc<ModelRoleMap> {
        self.role_routes.load_full()
    }

    /// ★ 写:原子替换整个 map。
    pub fn update_role_route(&self, role: ModelRole, model_id: ModelId) {
        let mut new_map = (**self.role_routes.load()).clone();
        new_map.set(role, model_id);
        self.role_routes.store(Arc::new(new_map));
    }

    pub fn get_provider(&self, provider_id: &str) -> Option<Arc<dyn ModelProvider>> {
        self.providers.get(provider_id).cloned()
    }

    /// 按 ModelRole 解析出 (provider, model)。读当前快照。
    pub fn resolve_for_role(&self, role: ModelRole) -> Result<ResolvedModel, RegistryError> {
        let routes = self.role_routes.load();
        let model_id = routes.get(role).ok_or(RegistryError::RoleNotMapped(role))?.clone();
        self.resolve_model_id(&model_id)
    }

    pub fn resolve_for_agent(&self, agent_role: AgentRole) -> Result<ResolvedModel, RegistryError> {
        self.resolve_for_role(ModelRole::from_agent_role(agent_role))
    }

    pub fn resolve_model_id(&self, id: &ModelId) -> Result<ResolvedModel, RegistryError> {
        let (prov_id, model_name) = parse_model_id(id)?;
        let provider = self.get_provider(&prov_id)
            .ok_or_else(|| RegistryError::ProviderNotFound(prov_id.clone()))?;
        Ok(ResolvedModel {
            provider, model: model_name, model_id: id.clone(),
        })
    }

    pub fn next_fallback(
        &self, failed: &ModelId, requires: &ModelCapabilities,
    ) -> Option<ResolvedModel> {
        let start = self.fallback_order.iter()
            .position(|id| id == failed).unwrap_or(0);
        for candidate in &self.fallback_order[start + 1..] {
            if let Ok(resolved) = self.resolve_model_id(candidate) {
                let caps = resolved.provider.capabilities(&resolved.model);
                if caps.satisfies(requires) {
                    return Some(resolved);
                }
            }
        }
        None
    }

    pub fn pricing(&self, model_id: &ModelId) -> Pricing {
        self.pricing_table.get(model_id).cloned().unwrap_or_default()
    }
}

fn parse_model_id(id: &str) -> Result<(String, String), RegistryError> {
    // openrouter 前缀优先
    if let Some(rest) = id.strip_prefix("openrouter/") {
        return Ok(("openrouter".into(), rest.into()));
    }
    let (prov, model) = id.split_once('/')
        .ok_or_else(|| RegistryError::InvalidModelId(id.into()))?;
    Ok((prov.into(), model.into()))
}
```

**并发可见性(审查 §3.5 的回应)**:

- 每个 turn 开始时 `registry.role_routes_snapshot()` 取当前快照,turn 内部用这个快照。
- `/model` 命令调 `registry.update_role_route(...)`,原子替换 map,下一 turn 生效。
- 读是 lock-free(arc-swap 内部是原子指针),写是原子 swap。无死锁、无撕裂。

### 4.1 ModelRoleMap

```rust
#[derive(Debug, Clone, Default)]
pub struct ModelRoleMap {
    entries: BTreeMap<ModelRole, ModelId>,
}

impl ModelRoleMap {
    pub fn get(&self, role: ModelRole) -> Option<&ModelId> {
        self.entries.get(&role).or_else(|| self.entries.get(&ModelRole::Main))
    }

    pub fn set(&mut self, role: ModelRole, model: ModelId) {
        self.entries.insert(role, model);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Plan,
    Main,
    Implement,
    Verify,       // check phase 用
    Finish,       // ★ 新增:finish phase 独立
    Research,
    Debug,
    Advisor,
    HaikuSummary,
}

impl ModelRole {
    pub fn from_agent_role(agent: AgentRole) -> Self {
        match agent {
            AgentRole::Plan => Self::Plan,
            AgentRole::Research => Self::Research,
            AgentRole::Implement => Self::Implement,
            AgentRole::Check => Self::Verify,
            AgentRole::Finish => Self::Finish,     // ★
            AgentRole::Debug => Self::Debug,
            AgentRole::Script => Self::Main,
        }
    }
}
```

## 5. Anthropic Provider 实现

```rust
// crates/sakura-provider-anthropic/src/lib.rs

pub struct AnthropicProvider {
    api_key: SecretString,
    base_url: String,
    client: reqwest::Client,
    beta_features: Vec<String>,
}

impl AnthropicProvider {
    pub fn new(config: AnthropicConfig) -> Result<Self, ProviderError> {
        let client = reqwest::Client::builder()
            .user_agent(format!("sakura/{}", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(600))
            .build()?;
        Ok(Self {
            api_key: config.api_key,
            base_url: config.base_url.unwrap_or_else(|| "https://api.anthropic.com".into()),
            client,
            beta_features: config.beta_features,
        })
    }
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    fn id(&self) -> &str { "anthropic" }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(vec![
            ModelInfo {
                id: "claude-opus-4-7".into(),
                display_name: "Claude Opus 4.7".into(),
                context_window: 200_000,
                max_output: 64_000,
                capabilities: ModelCapabilities {
                    tool_use: true, vision: true, cache_control: true,
                    thinking: ThinkingSupport::Budgeted(64_000),
                    parallel_tool_calls: true,
                    json_mode: true, json_schema_mode: true, structured_output: true,
                    ..Default::default()
                },
                price_per_million: Pricing {
                    input: 15.0, output: 75.0, cached: 1.5, cache_creation: 18.75,
                },
            },
            ModelInfo {
                id: "claude-sonnet-4-6".into(),
                display_name: "Claude Sonnet 4.6".into(),
                context_window: 200_000,
                max_output: 64_000,
                capabilities: ModelCapabilities {
                    tool_use: true, vision: true, cache_control: true,
                    thinking: ThinkingSupport::Toggle,
                    json_mode: true, json_schema_mode: true, structured_output: true,
                    ..Default::default()
                },
                price_per_million: Pricing { input: 3.0, output: 15.0, cached: 0.3, cache_creation: 3.75 },
            },
            ModelInfo {
                id: "claude-haiku-4-5-20251001".into(),
                display_name: "Claude Haiku 4.5".into(),
                context_window: 200_000,
                max_output: 32_000,
                capabilities: ModelCapabilities {
                    tool_use: true, vision: true, cache_control: true,
                    json_mode: true, json_schema_mode: true,
                    ..Default::default()
                },
                price_per_million: Pricing { input: 0.8, output: 4.0, cached: 0.08, cache_creation: 1.0 },
            },
        ])
    }

    fn capabilities(&self, model: &str) -> ModelCapabilities {
        futures::executor::block_on(self.list_models())
            .ok()
            .and_then(|models| models.into_iter().find(|m| m.id == model))
            .map(|m| m.capabilities)
            .unwrap_or_default()
    }

    async fn chat(&self, req: ChatRequest)
        -> Result<Pin<Box<dyn Stream<Item = ChatEvent> + Send>>, ProviderError>
    {
        let body = self.build_request_body(&req)?;
        let response = self.client.post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", self.api_key.expose_secret())
            .header("anthropic-version", "2023-06-01")
            .header("anthropic-beta", self.beta_features.join(","))
            .json(&body)
            .send().await
            .map_err(ProviderError::Network)?;

        if !response.status().is_success() {
            return Err(parse_anthropic_error(response).await);
        }

        let stream = response.bytes_stream()
            .map(|chunk| parse_sse_chunk(chunk))
            .flatten();

        Ok(Box::pin(stream))
    }

    fn scrub_for_fallback(&self, messages: &mut [Message]) {
        for msg in messages {
            if let Message::Assistant(a) = msg {
                a.signature = None;
                a.citations.clear();
                a.thinking_blocks.clear();
            }
        }
    }

    fn estimate_tokens(&self, messages: &[Message]) -> Result<u64, ProviderError> {
        let enc = tiktoken_rs::cl100k_base().map_err(|e| ProviderError::TokenizerInit(e.to_string()))?;
        let mut total = 0u64;
        for msg in messages {
            total += enc.encode_with_special_tokens(&msg.to_text()).len() as u64;
        }
        Ok(total)
    }

    /// ★ 使用 Anthropic 官方 /v1/messages/count_tokens endpoint,精确。
    async fn enforced_limit_tokens(&self, messages: &[Message]) -> Result<u64, ProviderError> {
        let body = self.build_count_tokens_body(messages)?;
        let response = self.client.post(format!("{}/v1/messages/count_tokens", self.base_url))
            .header("x-api-key", self.api_key.expose_secret())
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send().await.map_err(ProviderError::Network)?;
        if !response.status().is_success() {
            // 服务端没支持就 fallback 到估算 + 20% buffer
            let est = self.estimate_tokens(messages)?;
            return Ok((est as f64 * 1.20).ceil() as u64);
        }
        #[derive(serde::Deserialize)]
        struct Resp { input_tokens: u64 }
        let resp: Resp = response.json().await.map_err(ProviderError::Network)?;
        Ok(resp.input_tokens)
    }
}
```

## 6. OpenAI Provider

OpenAI 支持两种 API:`/v1/chat/completions`(旧)和 `/v1/responses`(新)。Sakura 默认用 Responses API(更强的工具支持)。

```rust
pub struct OpenAIProvider {
    api_key: SecretString,
    base_url: String,
    client: reqwest::Client,
    api_type: OpenAIApiType,
}

pub enum OpenAIApiType {
    Completions,
    Responses,
}
```

OpenAI 的 `complete_structured` 走 `/v1/chat/completions` 的 `tools` + `tool_choice: {"type": "function", "function": {"name": "output"}}` 模式,效率比纯 JSON 模式高,但实现复杂。覆写 trait 默认实现。

## 7. Gemini Provider

Gemini 的 API 和 Anthropic/OpenAI 都不同:

- 用 `generateContent` 或 `streamGenerateContent` 端点
- tool 叫 `functionDeclarations`
- role 叫 `user` / `model` / `function`
- system 叫 `systemInstruction`

通过 trait 抽象,agent loop 看不到这些差异。

## 8. OpenAI-Compatible Provider

```rust
pub struct OpenAICompatibleProvider {
    name: String,
    base_url: String,
    api_key: Option<SecretString>,
    default_caps: ModelCapabilities,
}
```

用于 Ollama、vLLM、LocalAI、LMStudio 等。能力默认保守,用户可以通过 config 覆盖。

```toml
[providers.ollama]
type = "openai-compatible"
name = "ollama"
base_url = "http://localhost:11434"
default_caps = { tool_use = true, vision = false, json_mode = false, structured_output = false }
```

## 9. OpenRouter Provider

OpenRouter 代理几十种模型。它的 ID 是 `anthropic/claude-3.5-sonnet` 这种,但在 Sakura 里要加 `openrouter/` 前缀。已在 §4 的 `parse_model_id` 里处理。

## 10. 完整配置示例

```toml
# ~/.sakura/config.toml

[providers.anthropic]
type = "anthropic"
api_key = "$ANTHROPIC_API_KEY"
base_url = "https://api.anthropic.com"
beta_features = ["tools-2024-05-16", "prompt-caching-2024-07-31", "interleaved-thinking-2025-05-14"]

[providers.openai]
type = "openai"
api_key = "$OPENAI_API_KEY"
api_type = "responses"

[providers.ollama]
type = "openai-compatible"
base_url = "http://localhost:11434"

[providers.openrouter]
type = "openrouter"
api_key = "$OPENROUTER_API_KEY"
http_referer = "https://sakura.dev"
site_name = "Sakura Code"

# ★ Role-based 路由(finish 与 verify 分离)
[model_roles]
plan = "anthropic/claude-opus-4-7"
main = "anthropic/claude-sonnet-4-6"
implement = "anthropic/claude-sonnet-4-6"
verify = "anthropic/claude-haiku-4-5-20251001"     # check 用 Haiku
finish = "anthropic/claude-opus-4-7"                # finish 用 Opus
research = "anthropic/claude-sonnet-4-6"
debug = "anthropic/claude-opus-4-7"
advisor = "openai/gpt-5.4"
haiku_summary = "anthropic/claude-haiku-4-5-20251001"

fallback_order = [
    "anthropic/claude-sonnet-4-6",
    "anthropic/claude-haiku-4-5-20251001",
    "openai/gpt-5.4",
    "openai/gpt-5-mini",
]

[budget]
daily_limit_usd = 50.0
per_session_limit_usd = 5.0
```

## 11. 流水线中的 Role 路由

```rust
impl PipelineEngine {
    async fn spawn_agent_for_phase(&self, phase: Phase) -> Result<AgentHandle, PipelineError> {
        let role = phase.agent_role();
        // 在构造 engine 时解析一次,engine 内部 turn-by-turn 再读 snapshot
        let resolved = self.registry.resolve_for_agent(role)
            .map_err(|_| PipelineError::NoModelForRole(role))?;

        let cfg = self.base_config.clone_with_role_default(ModelRole::from_agent_role(role));
        let engine = QueryEngine::new(cfg).await?;

        let handle = AgentHandle::new(engine, phase);
        self.registry_store.add(&handle).await?;
        Ok(handle)
    }
}
```

### 11.1 为什么 AgentRole vs ModelRole

- **AgentRole**:流水线里的工作角色(Research/Plan/Implement/Check/Finish/Debug),和 phase 对应。
- **ModelRole**:模型槽位(Plan/Main/Implement/Verify/Finish/Research/Debug/Advisor/HaikuSummary),给配置用。

两者通常多对多(AgentRole::Check → ModelRole::Verify;AgentRole::Finish → ModelRole::Finish),保留差异化余地。

### 11.2 运行时动态切换

```
/model plan=claude-opus-4-7
/model implement=gpt-5.4
/model finish=claude-opus-4-7     # 新增 finish 独立路由
/model verify=llama3.1
```

会调 `ProviderRegistry::update_role_route`,下一轮调用生效。并发可见性通过 arc-swap 保证。

## 12. 能力协商与 Fallback

```rust
impl ModelCapabilities {
    pub fn satisfies(&self, requirements: &Self) -> bool {
        (!requirements.tool_use || self.tool_use)
            && (!requirements.vision || self.vision)
            && (!requirements.cache_control || self.cache_control)
            && (!requirements.json_mode || self.json_mode)
            && (!requirements.json_schema_mode || self.json_schema_mode)
            && (!requirements.structured_output || self.structured_output)
            && (matches!(requirements.thinking, ThinkingSupport::None) ||
                !matches!(self.thinking, ThinkingSupport::None))
    }

    pub fn infer_from_request(req: &ChatRequest) -> Self {
        let has_images = req.messages.iter().any(|m| m.has_images());
        let has_json_schema = matches!(req.response_format, Some(ResponseFormat::JsonSchema(_)));
        Self {
            tool_use: !req.tools.is_empty(),
            vision: has_images,
            cache_control: !req.cache_control.breakpoints.is_empty(),
            thinking: if req.thinking.enabled {
                ThinkingSupport::Toggle
            } else {
                ThinkingSupport::None
            },
            json_schema_mode: has_json_schema,
            ..Default::default()
        }
    }
}
```

## 13. Prompt Caching

Anthropic 的 prompt caching 让重复出现的 system prompt / tool list / 长消息头部被缓存——后续调用只付 10% 的 input token 费用。

Agent Loop 的 PreApiPipeline 在以下位置自动打 cache breakpoint:

1. **system prompt 末尾**:整个 session 的 system 几乎不变,值得 cache
2. **tool list 末尾**:tools 列表在 session 生命周期内固定
3. **最后一条 user message 之前**:历史对话可以 cache

**流水线的 cache 优势**:

- 如果 plan/implement/check 都用 Opus,它们的 system prompt + tool list 完全一致
- 第二个 phase 开始,整个流水线的重复部分都走 cache
- 总成本降 40-60%(按 Trellis 实测)

```rust
impl PreApiPipeline {
    fn plan_cache_breakpoints(&self, msgs: &[Message]) -> Vec<MessageIdx> {
        let mut breaks = Vec::new();
        if matches!(msgs.first(), Some(Message::System(_))) {
            breaks.push(MessageIdx(0));
        }
        if let Some(last_hit) = self.state.last_cache_hit {
            breaks.push(last_hit);
        }
        if let Some(last_user_idx) = msgs.iter().rposition(|m| matches!(m, Message::User(_))) {
            if last_user_idx > 0 {
                breaks.push(MessageIdx(last_user_idx - 1));
            }
        }
        breaks
    }
}
```

## 14. Fallback 流程

```rust
impl RecoveryPipeline {
    async fn try_fallback(
        &self, failed: &ModelId, req: &mut ChatRequest,
    ) -> Option<ResolvedModel> {
        let caps_needed = ModelCapabilities::infer_from_request(req);
        let fallback = self.registry.next_fallback(failed, &caps_needed)?;

        let failed_provider = self.registry
            .get_provider(&parse_model_id(failed).ok()?.0)?;
        failed_provider.scrub_for_fallback(&mut req.messages);

        req.model = fallback.model.clone();

        tracing::info!(failed_model = %failed, new_model = %fallback.model_id, "fallback");
        Some(fallback)
    }
}
```

Fallback 触发条件:

- `ProviderError::ServerError { status: 500..=599, .. }`
- `ProviderError::RateLimit { retry_after: None }`
- 多次重试仍失败

## 15. 成本跟踪

```rust
pub struct CostTracker {
    by_role: BTreeMap<ModelRole, RoleCost>,
    by_phase: BTreeMap<Phase, PhaseCost>,
    total: f64,
    budget: Option<f64>,
}

#[derive(Default, Debug, Clone)]
pub struct RoleCost {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Default, Debug, Clone)]
pub struct PhaseCost {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub ralph_iterations: u32,
}

impl CostTracker {
    pub fn record(
        &mut self, role: ModelRole, phase: Option<Phase>, model: &ModelId, usage: &Usage,
        pricing_table: &PricingTable,
    ) {
        let price = pricing_table.get(model).cloned().unwrap_or_default();
        let cost = usage.input_tokens as f64 * price.input / 1e6
                 + usage.output_tokens as f64 * price.output / 1e6
                 + usage.cached_tokens as f64 * price.cached / 1e6
                 + usage.cache_creation_tokens as f64 * price.cache_creation / 1e6;

        let entry = self.by_role.entry(role).or_default();
        entry.input_tokens += usage.input_tokens;
        entry.output_tokens += usage.output_tokens;
        entry.cached_tokens += usage.cached_tokens;
        entry.cost_usd += cost;
        self.total += cost;

        if let Some(phase) = phase {
            let pentry = self.by_phase.entry(phase).or_default();
            pentry.cost_usd += cost;
            pentry.input_tokens += usage.input_tokens;
            pentry.output_tokens += usage.output_tokens;
        }

        if let Some(budget) = self.budget {
            if self.total >= budget {
                tracing::warn!(total = self.total, "budget exceeded");
            }
        }
    }
}
```

**`sakura status` 按 phase 显示成本**(注意 finish 独立显示):

```
Task: user-auth
Total cost: $1.53

Per phase:
  research (Sonnet):  $0.12  (45K in, 1K out)
  plan (Opus):        $0.45  (12K in, 2K out)
  implement (Sonnet): $0.34  (32K in, 8K out, 18K cached)
  check (Haiku):      $0.02  (15K in, 500 out)
  finish (Opus):      $0.60  (8K in, 1.5K out, separate from verify)

Per role:
  plan → Opus:        $0.45
  implement → Sonnet: $0.34
  verify → Haiku:     $0.02
  finish → Opus:      $0.60
  research → Sonnet:  $0.12
```

## 16. 错误分类

```rust
#[derive(thiserror::Error, Debug)]
pub enum ProviderError {
    #[error("authentication failed")]
    AuthFailed,
    #[error("rate limited, retry after {retry_after:?}")]
    RateLimit { retry_after: Option<Duration> },
    #[error("prompt too long: {tokens} tokens, limit {limit}")]
    PromptTooLong { tokens: u64, limit: u64 },
    #[error("max output tokens exceeded")]
    MaxOutputTokens,
    #[error("content filtered: {reason}")]
    ContentFilter { reason: String },
    #[error("network: {0}")]
    Network(#[from] reqwest::Error),
    #[error("server error {status}: {body}")]
    ServerError { status: u16, body: String },
    #[error("model not found: {0}")]
    ModelNotFound(String),
    #[error("capability mismatch: need {required:?}, got {actual:?}")]
    CapabilityMismatch { required: ModelCapabilities, actual: ModelCapabilities },
    #[error("tokenizer init: {0}")]
    TokenizerInit(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("timeout")]
    Timeout,
}
```

## 17. 测试

### 17.1 FakeProvider

```rust
pub struct FakeProvider {
    expected: Arc<Mutex<VecDeque<Vec<ChatEvent>>>>,
    structured_responses: Arc<Mutex<VecDeque<serde_json::Value>>>,
    capabilities: ModelCapabilities,
}

impl FakeProvider {
    pub fn new() -> Self {
        Self {
            expected: Arc::new(Mutex::new(VecDeque::new())),
            structured_responses: Arc::new(Mutex::new(VecDeque::new())),
            capabilities: ModelCapabilities {
                tool_use: true, json_schema_mode: true, structured_output: true,
                ..Default::default()
            },
        }
    }

    pub fn respond_with(self, events: Vec<ChatEvent>) -> Self {
        self.expected.lock().push_back(events);
        self
    }

    pub fn expect_phase(self, _phase: Phase, events: Vec<ChatEvent>) -> Self {
        self.respond_with(events)
    }

    pub fn expect_structured<T: serde::Serialize>(self, value: T) -> Self {
        self.structured_responses.lock().push_back(serde_json::to_value(value).unwrap());
        self
    }
}

#[async_trait]
impl ModelProvider for FakeProvider {
    fn id(&self) -> &str { "fake" }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(vec![ModelInfo {
            id: "fake".into(), display_name: "Fake".into(),
            context_window: 200_000, max_output: 64_000,
            capabilities: self.capabilities.clone(),
            price_per_million: Pricing { input: 0.0, output: 0.0, cached: 0.0, cache_creation: 0.0 },
        }])
    }

    fn capabilities(&self, _: &str) -> ModelCapabilities { self.capabilities.clone() }

    async fn chat(&self, _: ChatRequest)
        -> Result<Pin<Box<dyn Stream<Item = ChatEvent> + Send>>, ProviderError>
    {
        let events = self.expected.lock().pop_front()
            .ok_or_else(|| ProviderError::InvalidResponse("no expected events".into()))?;
        Ok(Box::pin(futures::stream::iter(events)))
    }

    fn scrub_for_fallback(&self, _: &mut [Message]) {}
    fn estimate_tokens(&self, _: &[Message]) -> Result<u64, ProviderError> { Ok(0) }

    async fn complete_structured<T: DeserializeOwned + Send + 'static>(
        &self, _prompt: &str, _schema: &schemars::schema::RootSchema, _model: &str,
    ) -> Result<T, ProviderError> {
        let value = self.structured_responses.lock().pop_front()
            .ok_or_else(|| ProviderError::InvalidResponse("no expected structured".into()))?;
        serde_json::from_value(value)
            .map_err(|e| ProviderError::InvalidResponse(format!("{e}")))
    }
}
```

### 17.2 契约测试

每个真实 provider 有一组契约测试(需要真 API key,不跑在 CI):

- 简单 prompt → TextDelta
- 工具 prompt → ToolUseStart/End
- 超长 prompt → PromptTooLong
- 触发 rate limit → RateLimit
- structured output:`complete_structured<SomeSchema>` 返回正确结构
- `enforced_limit_tokens` 与真实 tokenizer 一致

```bash
cargo test --features contract-tests -p sakura-provider-anthropic
```

### 17.3 并发路由修改测试

验证 `arc-swap` 语义正确:

```rust
#[tokio::test]
async fn test_role_route_concurrent_update() {
    let registry = ProviderRegistry::new(initial_map());

    let r1 = registry.role_routes_snapshot();

    // 修改一个 role
    registry.update_role_route(ModelRole::Plan, "openai/gpt-5.4".into());

    let r2 = registry.role_routes_snapshot();

    // 老快照不变
    assert_eq!(r1.get(ModelRole::Plan).unwrap(), "anthropic/claude-opus-4-7");
    // 新快照有新值
    assert_eq!(r2.get(ModelRole::Plan).unwrap(), "openai/gpt-5.4");
}
```

## 18. 性能考虑

### 18.1 Stream 背压

`chat()` 返回的 stream 通过 `mpsc::channel(1024)`。UI 消费慢就丢 TextDelta(保留 MessageStop、Error、ToolUseStart/End)。详见 01 §13.1 的背压矩阵。

### 18.2 连接复用

每个 provider 一个 `reqwest::Client`,全局共享 `Arc<Client>`,连接池复用。

### 18.3 并发请求

fork subagent 时父和子同时跑,每个独立连接。

## 19. 未来扩展

- **Batch API**(Anthropic、OpenAI):swarm agent 并行提问
- **Realtime API**(OpenAI Audio):语音模式
- **Embedding API**:RAG 支持
- **Fine-tuning API**:用户微调模型

## 20. 本文档的位置

- **调用方**:agent loop(01-agent-loop.md)
- **配置**:config 系统(11-cli-config.md)
- **成本**:session memory(08-session-memory.md)
- **结构化输出**:plan agent(07-multi-agent.md §8)

**与流水线交集**:

- role_routes(带 arc-swap)决定流水线每个 phase 的模型
- cost tracker 按 role / phase 聚合(含新 Finish role)
- fallback 链决定流水线的韧性

---

下一份文档(`03-tool-system.md`)定义 Tool 系统——特别是 `Task`/`TaskOutput`/`TaskStop` 三件套和 `SideEffects::Delegated` 副作用类型。
