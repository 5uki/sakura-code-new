# 06. Sakura Code · MCP 集成

本文档规定 `sakura-mcp`:Model Context Protocol 客户端。MCP 是第三方能力(数据库、API、文件系统、GitHub、向量存储等)作为一等 tool、resource、prompt 插入 Sakura Code 的方式。

**本次修订要点**(回应审查 §7):

- **StdioTransport 用 LSP-style framing**(§4.1):`Content-Length: N\r\n\r\n{...}`,不是 newline JSON。这是协议正确性的致命修正。
- **McpConnection 层分离**(§4):Transport trait 只管 bytes,request-id 匹配、notification 分发在 Connection 层。
- **`McpServerConfig` 全字段化**(§3):加 `headers`、`scope`、`risk_overrides`——配置示例和 Rust 类型一字不差。
- **MCP tool 风险通过用户 `risk_overrides` 声明**(§8):不让 server 自报风险。
- **Elicitation 带 cancel + timeout**(§12):避免死锁。

---

## 1. MCP 是什么

MCP(Model Context Protocol)是一个基于 JSON-RPC 的协议,让外部进程向 AI 暴露三类能力:

- **Tool**:AI 可以调用的函数
- **Resource**:AI 可以读取的文件/数据
- **Prompt**:AI 可以使用的 prompt 模板

Sakura 作为 MCP **客户端**,连接多个 MCP server 并把它们的能力聚合到 tool registry。

## 2. 支持的传输

| 传输 | 说明 | 适用场景 |
|------|------|---------|
| stdio | 子进程 stdin/stdout,**LSP-style framing** | 本地 tool(最常见) |
| SSE | Server-Sent Events HTTP | 远程 server,单向流式 |
| HTTP Streamable | 双向 JSON HTTP | 远程 server,标准 |
| WebSocket | 长连接 | 远程 server,低延迟 |

## 3. 核心类型

```rust
// crates/sakura-mcp/src/lib.rs

pub struct McpManager {
    servers: Arc<RwLock<BTreeMap<ServerId, Arc<McpConnection>>>>,
    tool_registry: Arc<ToolRegistry>,
    resource_registry: Arc<ResourceRegistry>,
}

pub struct McpConnection {
    pub id: ServerId,
    pub config: McpServerConfig,
    pub transport: Arc<dyn Transport>,
    pub capabilities: ArcSwap<ServerCapabilities>,
    pub tools: ArcSwap<Vec<McpToolInfo>>,
    pub resources: ArcSwap<Vec<McpResourceInfo>>,
    pub prompts: ArcSwap<Vec<McpPromptInfo>>,
    pub state: Arc<Mutex<ServerState>>,
    pending: Arc<Mutex<HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>>>,
    notif_tx: broadcast::Sender<JsonRpcNotification>,
    reader_task: JoinHandle<()>,
}

pub struct McpServerConfig {
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,  // ★ 新增
    pub transport: TransportKind,
    pub oauth: Option<OAuthConfig>,
    pub allowed_tools: Option<BTreeSet<String>>,
    pub scope: McpScope,                      // ★ 新增
    pub risk_overrides: BTreeMap<String, RiskClass>, // ★ 新增
}

pub enum TransportKind {
    Stdio,
    Sse,
    Http,
    Websocket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpScope {
    #[default]
    Session,     // 一个 MCP server 实例伴随整个 session
    Task,        // 每个 task(每个流水线)起一个独立 server 实例
    Phase,       // 每个 phase 重新启动 server
}
```

## 4. Transport 与 Connection 分层

**关键修改(审查 §7.2 的回应)**:Transport 只管 bytes;Connection 层做 request-id 匹配、notification 分发。

```rust
#[async_trait]
pub trait Transport: Send + Sync {
    /// 发送一帧完整消息。
    async fn send(&self, msg: JsonRpcMessage) -> Result<(), TransportError>;

    /// 接收一帧完整消息(用于一次性 recv,通常 Connection 层把 reader_task 单线处理)。
    async fn recv(&self) -> Result<JsonRpcMessage, TransportError>;

    async fn close(&self) -> Result<(), TransportError>;
}

#[derive(thiserror::Error, Debug)]
pub enum TransportError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("framing: {0}")]
    Framing(String),
    #[error("parse: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("closed")]
    Closed,
}
```

### 4.1 StdioTransport(LSP-style framing)

**审查 §7.1 的核心修正**:MCP 的 stdio 传输使用和 LSP 相同的 framing 协议:

```
Content-Length: 123\r\n
Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n  (可选)
\r\n
{json body}
```

```rust
pub struct StdioTransport {
    child: Arc<Mutex<tokio::process::Child>>,
    writer: Arc<Mutex<tokio::process::ChildStdin>>,
    reader_rx: mpsc::Receiver<JsonRpcMessage>,
}

impl StdioTransport {
    pub async fn spawn(config: &McpServerConfig) -> Result<Self, TransportError> {
        let mut cmd = tokio::process::Command::new(
            config.command.as_ref().ok_or_else(|| TransportError::Framing("no command".into()))?
        );
        cmd.args(&config.args)
            .envs(&config.env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| TransportError::Framing("no stdin".into()))?;
        let stdout = child.stdout.take().ok_or_else(|| TransportError::Framing("no stdout".into()))?;

        let (tx, rx) = mpsc::channel(128);
        tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(stdout);
            loop {
                match read_framed(&mut reader).await {
                    Ok(msg) => {
                        if tx.send(msg).await.is_err() { break; }
                    }
                    Err(e) => {
                        tracing::error!(?e, "framed read failed");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            writer: Arc::new(Mutex::new(stdin)),
            reader_rx: rx,
        })
    }
}

#[async_trait]
impl Transport for StdioTransport {
    async fn send(&self, msg: JsonRpcMessage) -> Result<(), TransportError> {
        let body = serde_json::to_vec(&msg)?;
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        let mut w = self.writer.lock().await;
        use tokio::io::AsyncWriteExt;
        w.write_all(header.as_bytes()).await?;
        w.write_all(&body).await?;
        w.flush().await?;
        Ok(())
    }

    async fn recv(&self) -> Result<JsonRpcMessage, TransportError> {
        // Transport 的 recv 是 peek-style,通常 Connection 层用 reader_rx 直接收
        // 这里给单次测试路径用
        let mut rx = unsafe { &mut *(&self.reader_rx as *const _ as *mut mpsc::Receiver<JsonRpcMessage>) };
        rx.recv().await.ok_or(TransportError::Closed)
    }

    async fn close(&self) -> Result<(), TransportError> {
        let mut child = self.child.lock().await;
        child.kill().await.ok();
        child.wait().await.ok();
        Ok(())
    }
}

/// LSP-style framed read.
async fn read_framed<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<JsonRpcMessage, TransportError> {
    use tokio::io::AsyncBufReadExt;
    use tokio::io::AsyncReadExt;

    // 1. 读 headers 直到空行
    let mut headers = HashMap::<String, String>::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Err(TransportError::Closed);
        }
        let trimmed = line.trim_end_matches(|c| c == '\r' || c == '\n');
        if trimmed.is_empty() {
            break;
        }
        let (k, v) = trimmed.split_once(':')
            .ok_or_else(|| TransportError::Framing(format!("bad header: {trimmed}")))?;
        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
    }

    // 2. 读 Content-Length
    let len_str = headers.get("content-length")
        .ok_or_else(|| TransportError::Framing("no Content-Length header".into()))?;
    let len: usize = len_str.parse()
        .map_err(|_| TransportError::Framing(format!("bad Content-Length: {len_str}")))?;

    // 3. 读 body
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;

    // 4. 解析 JSON
    Ok(serde_json::from_slice(&buf)?)
}
```

### 4.2 HttpTransport

```rust
pub struct HttpTransport {
    client: reqwest::Client,
    url: String,
    session_id: Arc<RwLock<Option<String>>>,
    headers: reqwest::header::HeaderMap,
}

impl HttpTransport {
    pub fn new(config: &McpServerConfig) -> Result<Self, TransportError> {
        let url = config.url.clone().ok_or_else(|| TransportError::Framing("no url".into()))?;
        let mut headers = reqwest::header::HeaderMap::new();
        for (k, v) in &config.headers {
            headers.insert(
                reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| TransportError::Framing(e.to_string()))?,
                reqwest::header::HeaderValue::from_str(v).map_err(|e| TransportError::Framing(e.to_string()))?,
            );
        }
        Ok(Self {
            client: reqwest::Client::new(),
            url,
            session_id: Arc::default(),
            headers,
        })
    }
}
```

### 4.3 SseTransport / WebsocketTransport

略(用标准 SSE 客户端和 `tokio-tungstenite`)。

## 5. JSON-RPC

```rust
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(untagged)]
pub enum JsonRpcMessage {
    Request(JsonRpcRequest),
    Response(JsonRpcResponse),
    Notification(JsonRpcNotification),
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: RequestId,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: RequestId,
    pub result: Option<Value>,
    pub error: Option<JsonRpcError>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Hash, PartialEq, Eq)]
#[serde(untagged)]
pub enum RequestId {
    Num(i64),
    Str(String),
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}
```

## 6. McpConnection 层(request-id 匹配)

```rust
impl McpConnection {
    pub async fn spawn(config: McpServerConfig) -> Result<Arc<Self>, McpError> {
        let transport: Arc<dyn Transport> = match config.transport {
            TransportKind::Stdio => Arc::new(StdioTransport::spawn(&config).await?),
            TransportKind::Http => Arc::new(HttpTransport::new(&config)?),
            TransportKind::Sse => Arc::new(SseTransport::new(&config)?),
            TransportKind::Websocket => Arc::new(WebsocketTransport::new(&config)?),
        };

        let pending: Arc<Mutex<HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (notif_tx, _) = broadcast::channel(256);

        let pending_cl = pending.clone();
        let notif_tx_cl = notif_tx.clone();
        let transport_cl = transport.clone();
        let reader_task = tokio::spawn(async move {
            loop {
                match transport_cl.recv().await {
                    Ok(JsonRpcMessage::Response(resp)) => {
                        let mut p = pending_cl.lock().await;
                        if let Some(tx) = p.remove(&resp.id) {
                            let _ = tx.send(resp);
                        } else {
                            tracing::warn!(?resp.id, "unmatched response id");
                        }
                    }
                    Ok(JsonRpcMessage::Notification(n)) => {
                        let _ = notif_tx_cl.send(n);
                    }
                    Ok(JsonRpcMessage::Request(req)) => {
                        // server → client request(比如 sampling/createMessage)
                        // 由 Connection 的 on_request hook 处理
                        tracing::debug!(?req.method, "server-initiated request");
                    }
                    Err(TransportError::Closed) => break,
                    Err(e) => {
                        tracing::error!(?e, "transport read error");
                        break;
                    }
                }
            }
        });

        let mut conn = Arc::new(Self {
            id: ServerId::new(),
            config,
            transport,
            capabilities: ArcSwap::from_pointee(ServerCapabilities::default()),
            tools: ArcSwap::from_pointee(Vec::new()),
            resources: ArcSwap::from_pointee(Vec::new()),
            prompts: ArcSwap::from_pointee(Vec::new()),
            state: Arc::new(Mutex::new(ServerState::Initializing)),
            pending,
            notif_tx,
            reader_task,
        });

        conn.initialize().await?;
        Ok(conn)
    }

    pub async fn request(
        &self, req: JsonRpcRequest, timeout: Duration,
    ) -> Result<JsonRpcResponse, McpError> {
        let (tx, rx) = oneshot::channel();
        {
            let mut p = self.pending.lock().await;
            p.insert(req.id.clone(), tx);
        }
        self.transport.send(JsonRpcMessage::Request(req.clone())).await?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => Err(McpError::ConnectionClosed),
            Err(_) => {
                let mut p = self.pending.lock().await;
                p.remove(&req.id);
                Err(McpError::ResponseTimeout(format!("{:?}", req.id)))
            }
        }
    }

    pub fn subscribe_notifications(&self) -> broadcast::Receiver<JsonRpcNotification> {
        self.notif_tx.subscribe()
    }
}
```

## 7. MCP 方法

| 方法 | 方向 | 用途 |
|------|------|------|
| `initialize` | client → server | 协商版本、能力 |
| `notifications/initialized` | client → server | 初始化完成 |
| `tools/list` | client → server | 列出 tool |
| `tools/call` | client → server | 调用 tool |
| `resources/list` | client → server | 列出 resource |
| `resources/read` | client → server | 读 resource |
| `prompts/list` | client → server | 列出 prompt |
| `prompts/get` | client → server | 取 prompt |
| `notifications/tools/list_changed` | server → client | tool 列表变化 |
| `notifications/progress` | server → client | 进度通知 |
| `elicitation/create` | server → client | server 要求用户确认 |
| `sampling/createMessage` | server → client | server 要 LLM 推理 |

## 8. 初始化握手

```rust
impl McpConnection {
    async fn initialize(&self) -> Result<(), McpError> {
        let init_req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: RequestId::Num(1),
            method: "initialize".into(),
            params: Some(serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "sampling": {},
                    "roots": { "listChanged": true },
                    "elicitation": {},
                },
                "clientInfo": { "name": "sakura", "version": env!("CARGO_PKG_VERSION") },
            })),
        };
        let resp = self.request(init_req, Duration::from_secs(30)).await?;
        if let Some(err) = resp.error {
            return Err(McpError::ServerError { code: err.code, message: err.message });
        }
        let caps: ServerCapabilities = resp.result
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        self.capabilities.store(Arc::new(caps));

        self.transport.send(JsonRpcMessage::Notification(JsonRpcNotification {
            jsonrpc: "2.0".into(),
            method: "notifications/initialized".into(),
            params: None,
        })).await?;

        self.refresh_tools().await?;
        self.refresh_resources().await?;
        self.refresh_prompts().await?;

        *self.state.lock().await = ServerState::Ready;
        Ok(())
    }

    async fn refresh_tools(&self) -> Result<(), McpError> {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: RequestId::Num(100 + rand_id()),
            method: "tools/list".into(),
            params: None,
        };
        let resp = self.request(req, Duration::from_secs(30)).await?;
        if let Some(Value::Object(m)) = resp.result {
            if let Some(Value::Array(arr)) = m.get("tools") {
                let tools: Vec<McpToolInfo> = arr.iter()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect();
                self.tools.store(Arc::new(tools));
            }
        }
        Ok(())
    }
}
```

## 9. MCP Tool 桥接(含用户 risk_overrides)

```rust
pub struct McpToolBridge {
    server_id: ServerId,
    connection: Arc<McpConnection>,
    tool_info: McpToolInfo,
    risk: RiskClass,           // ★ 从 config.risk_overrides 解析
}

#[async_trait]
impl Tool for McpToolBridge {
    fn name(&self) -> &str { &self.tool_info.name }
    fn schema(&self) -> Value { self.tool_info.input_schema.clone() }
    fn description(&self) -> &str { &self.tool_info.description }
    fn concurrency(&self) -> ConcurrencyHint {
        // MCP server 串行调用更安全(per-connection lock)
        ConcurrencyHint::ByResource
    }
    fn side_effects(&self) -> SideEffects {
        // ★ 用户声明的风险,不是 MCP server 自报
        match &self.risk {
            RiskClass::ReadOnly => SideEffects::None,
            RiskClass::LocalWrite => SideEffects::LocalWrite,
            RiskClass::Network => SideEffects::Network,
            RiskClass::Shell { .. } => SideEffects::Shell { classification: Some(self.risk.clone()) },
            RiskClass::Destructive => SideEffects::Destructive,
        }
    }
    fn resource_key(&self, _args: &Value) -> Option<ResourceKey> {
        Some(ResourceKey::McpConnection(self.server_id.to_string()))
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult, ToolError> {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: RequestId::Str(ctx.invocation_id.to_string()),
            method: "tools/call".into(),
            params: Some(serde_json::json!({
                "name": self.tool_info.name,
                "arguments": args,
            })),
        };
        let resp = self.connection.request(req, Duration::from_secs(300)).await
            .map_err(|e| ToolError::Other(e.to_string()))?;

        if let Some(err) = resp.error {
            return Err(ToolError::Other(format!("MCP error {}: {}", err.code, err.message)));
        }
        let result = resp.result.ok_or_else(|| ToolError::Other("no result".into()))?;
        Ok(parse_mcp_result(result)?)
    }
}
```

### 9.1 `risk_overrides` 配置

```toml
[mcp.servers.github]
transport = "stdio"
command = "github-mcp-server"
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "$GH_TOKEN" }
scope = "task"

[mcp.servers.github.risk_overrides]
"read_*" = "read_only"             # read_issue, read_pull_request 等
"list_*" = "read_only"
"create_pull_request" = "local_write"
"update_*" = "local_write"
"merge_pull_request" = "destructive"
"delete_*" = "destructive"
# 未覆盖的 default network
```

**关键**:Sakura 不信 MCP server 自报风险。由用户配置显式声明。未声明的默认 `Network`。

```rust
fn resolve_risk(tool_name: &str, overrides: &BTreeMap<String, RiskClass>) -> RiskClass {
    // 先尝试精确匹配,再 pattern 匹配
    if let Some(r) = overrides.get(tool_name) {
        return r.clone();
    }
    for (pattern, risk) in overrides {
        if let Some(stripped) = pattern.strip_suffix('*') {
            if tool_name.starts_with(stripped) {
                return risk.clone();
            }
        }
    }
    RiskClass::Network  // 默认
}
```

## 10. OAuth 支持

```rust
pub struct OAuthManager {
    keychain: Box<dyn Keychain>,
}

impl OAuthManager {
    pub async fn authenticate(&self, config: &OAuthConfig) -> Result<AccessToken, OAuthError> {
        if let Some(token) = self.keychain.get(&config.service_name).await? {
            if !token.is_expired() {
                return Ok(token);
            }
            if let Some(new_token) = self.refresh_token(&token, config).await? {
                self.keychain.set(&config.service_name, &new_token).await?;
                return Ok(new_token);
            }
        }
        let token = self.oauth_flow(config).await?;
        self.keychain.set(&config.service_name, &token).await?;
        Ok(token)
    }
}
```

## 11. 流水线中的 MCP

### 11.1 Create-PR phase 使用 GitHub MCP

```toml
[mcp.servers.github]
transport = "stdio"
command = "github-mcp-server"
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "$GH_TOKEN" }
scope = "task"
```

流水线的 `Phase::CreatePr` 不跑 AI agent,而是跑 `create_pr` 脚本。这个脚本调 MCP:

```rust
pub async fn cmd_create_pr(args: CreatePrArgs) -> Result<(), CliError> {
    // 1. commit changes
    run_git(["add", "-A"], &task.worktree_path).await?;
    run_git(["commit", "-m", &commit_message(&task)], &task.worktree_path).await?;

    // 2. push
    run_git(["push", "-u", "origin", &task.branch], &task.worktree_path).await?;

    // 3. 创建 PR via GitHub MCP(如果配置了)
    let pr_url = if let Some(github_mcp) = mcp_manager.get_server("github").await {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: RequestId::Str(uuid::Uuid::new_v4().to_string()),
            method: "tools/call".into(),
            params: Some(serde_json::json!({
                "name": "create_pull_request",
                "arguments": {
                    "repo": repo,
                    "title": task.title,
                    "body": pr_body(&task),
                    "head": task.branch,
                    "base": task.base_branch,
                    "draft": true,
                },
            })),
        };
        let resp = github_mcp.request(req, Duration::from_secs(30)).await?;
        // ...
        "https://github.com/...".to_string()
    } else {
        // fallback: 用 gh CLI
        gh_create_pr(&task).await?
    };

    task_store.update(&task.id, PhaseStateOwner::PipelineEngineOnly, |t| {
        t.pr_url = Some(pr_url.clone());
        t.status = TaskStatus::Review;
        Ok(())
    }).await?;
    Ok(())
}
```

### 11.2 Research phase 使用 exa MCP

```toml
[mcp.servers.exa]
transport = "http"
url = "https://api.exa.ai/mcp"
headers = { "X-API-Key" = "$EXA_API_KEY" }
scope = "session"
```

Research agent 的 scope 允许 exa MCP tool。

### 11.3 Plan phase 的 MCP 限制

Plan agent 只用 `Read / Glob / Grep` + 有限 MCP tool(比如 `linear__get_issue` 读需求上下文)。不允许破坏性 MCP tool。

## 12. 通知和 Progress / Elicitation(含 cancel+timeout)

### 12.1 Progress

```rust
impl McpToolBridge {
    async fn handle_progress(&self, notif: &JsonRpcNotification, ctx: &ToolContext) {
        if notif.method != "notifications/progress" { return; }
        let Some(params) = &notif.params else { return; };
        if let Some(progress_token) = params.get("progressToken") {
            // 匹配当前调用的 invocation id
            if progress_token.to_string() == ctx.invocation_id.to_string() {
                ctx.progress_tx.send(ToolProgress::Custom(params.clone())).await.ok();
            }
        }
    }
}
```

### 12.2 Elicitation(带 cancel + timeout)

```rust
impl McpConnection {
    async fn handle_elicitation(
        &self, req: JsonRpcRequest, cancel: CancellationToken, ui_tx: mpsc::Sender<UiQuery>,
    ) -> JsonRpcResponse {
        let params: ElicitationParams = match serde_json::from_value(req.params.unwrap_or_default()) {
            Ok(p) => p,
            Err(e) => return JsonRpcResponse {
                jsonrpc: "2.0".into(),
                id: req.id,
                result: None,
                error: Some(JsonRpcError { code: -32602, message: e.to_string(), data: None }),
            },
        };

        let (tx, rx) = oneshot::channel();
        ui_tx.send(UiQuery::Elicitation {
            request: params,
            reply_tx: tx,
        }).await.ok();

        // 5 分钟超时,或当前 tool cancel 时取消
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err("cancelled"),
            res = tokio::time::timeout(Duration::from_secs(300), rx) => {
                match res {
                    Ok(Ok(answer)) => Ok(answer),
                    Ok(Err(_)) => Err("reply channel closed"),
                    Err(_) => Err("timeout"),
                }
            }
        };

        match response {
            Ok(answer) => JsonRpcResponse {
                jsonrpc: "2.0".into(),
                id: req.id,
                result: Some(serde_json::to_value(answer).unwrap()),
                error: None,
            },
            Err(reason) => JsonRpcResponse {
                jsonrpc: "2.0".into(),
                id: req.id,
                result: None,
                error: Some(JsonRpcError {
                    code: match reason {
                        "cancelled" => -32800,
                        "timeout" => -32801,
                        _ => -32000,
                    },
                    message: reason.to_string(),
                    data: None,
                }),
            },
        }
    }
}
```

**关键**:elicitation 和当前 tool invocation 共享 cancel token。如果 tool 被取消,elicitation 也跟着取消,不会死锁。

## 13. 配置

```toml
# .sakura/config.toml

[mcp.servers.github]
transport = "stdio"
command = "github-mcp-server"
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "$GH_TOKEN" }
scope = "task"
allowed_tools = ["read_issue", "list_pull_requests", "create_pull_request"]
[mcp.servers.github.risk_overrides]
"read_*" = "read_only"
"list_*" = "read_only"
"create_pull_request" = "local_write"

[mcp.servers.linear]
transport = "http"
url = "https://mcp.linear.app"
oauth = { service_name = "linear", client_id = "sakura" }
scope = "session"

[mcp.servers.postgres]
transport = "stdio"
command = "mcp-server-postgres"
args = ["--connection-string", "$DATABASE_URL"]
allowed_tools = ["read_query", "list_schemas", "describe_table"]
scope = "session"
[mcp.servers.postgres.risk_overrides]
"read_query" = "read_only"
"describe_*" = "read_only"

[mcp.servers.exa]
transport = "http"
url = "https://api.exa.ai/mcp"
headers = { "X-API-Key" = "$EXA_API_KEY" }
scope = "session"
```

## 14. 流水线中的 MCP 注意事项

### 14.1 Per-phase MCP tool 白名单

```toml
[pipeline.phase_rules.plan.mcp]
allowed = ["linear__get_issue", "github__read_issue"]
denied = ["github__create_pr", "github__merge_pr"]

[pipeline.phase_rules.implement.mcp]
allowed = ["postgres__read_query", "exa__web_search"]
denied = ["github__*"]

[pipeline.phase_rules.check.mcp]
allowed = []  # Check phase 不用 MCP
```

### 14.2 MCP server 的 scope 管理

```rust
pub struct McpSessionManager {
    servers: Arc<RwLock<BTreeMap<ServerId, Arc<McpConnection>>>>,
}

impl McpSessionManager {
    pub async fn ensure_for_phase(&self, phase: Phase, task_id: &str) -> Result<(), McpError> {
        let mut servers = self.servers.write().await;
        let keys: Vec<_> = servers.keys().cloned().collect();
        for server_id in keys {
            let conn = servers.get(&server_id).cloned().unwrap();
            match conn.config.scope {
                McpScope::Session => continue,
                McpScope::Task => {
                    // TODO: 检测 task 绑定是否变化,如果变化就重启
                }
                McpScope::Phase => {
                    // 每个 phase 都重启
                    conn.transport.close().await.ok();
                    let new_conn = McpConnection::spawn(conn.config.clone()).await?;
                    servers.insert(server_id, new_conn);
                }
            }
        }
        Ok(())
    }
}
```

### 14.3 MCP tool 的审计

MCP tool 调用也走审计日志(见 05 §16)。额外字段:`mcp_server`。

## 15. 性能优化

### 15.1 连接池

HTTP/WebSocket transport 共用 `reqwest::Client` / `tokio-tungstenite` 连接。stdio 是独立进程。

### 15.2 请求复用

`tools/list`、`resources/list` 结果可以缓存。在 server 发 `notifications/list_changed` 时失效。

### 15.3 并发调用

`McpConnection::request` 的 `pending` map 支持并发请求——每个请求有唯一 id,reader_task 按 id 分发响应。

## 16. 错误处理

```rust
#[derive(thiserror::Error, Debug)]
pub enum McpError {
    #[error("transport: {0}")]
    Transport(#[from] TransportError),
    #[error("server error {code}: {message}")]
    ServerError { code: i32, message: String },
    #[error("timeout waiting for response to id {0}")]
    ResponseTimeout(String),
    #[error("unknown notification method: {0}")]
    UnknownNotification(String),
    #[error("capability mismatch: need {required}, got {actual}")]
    CapabilityMismatch { required: String, actual: String },
    #[error("oauth: {0}")]
    OAuth(String),
    #[error("connection closed")]
    ConnectionClosed,
    #[error("not initialized")]
    NotInitialized,
}
```

## 17. MCP server 开发指南

虽然 Sakura 是 MCP **客户端**,但也提供一个 **SDK** 让用户写 MCP server:

```rust
// sakura-mcp-server-sdk(单独 crate)

#[async_trait]
pub trait McpServerImpl: Send + Sync {
    async fn list_tools(&self) -> Vec<ToolInfo>;
    async fn call_tool(&self, name: &str, args: Value) -> Result<Value, McpError>;
    async fn list_resources(&self) -> Vec<ResourceInfo>;
    async fn read_resource(&self, uri: &str) -> Result<String, McpError>;
}
```

例子:一个查 PostgreSQL schema 的 MCP server 只需实现 5 个方法,~200 行。

## 18. 测试

### 18.1 Mock MCP server

```rust
pub struct MockMcpServer {
    tools: BTreeMap<String, Arc<dyn Fn(Value) -> Value + Send + Sync>>,
    resources: BTreeMap<String, Arc<dyn Fn() -> String + Send + Sync>>,
}

#[tokio::test]
async fn test_mcp_tool_call() {
    let mut mock = MockMcpServer::new();
    mock.register_tool("echo", |args| args);

    let client = McpConnection::connect_mock(mock).await.unwrap();
    let req = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: RequestId::Num(1),
        method: "tools/call".into(),
        params: Some(serde_json::json!({
            "name": "echo",
            "arguments": {"text": "hi"},
        })),
    };
    let resp = client.request(req, Duration::from_secs(5)).await.unwrap();
    assert!(resp.error.is_none());
}
```

### 18.2 Framing 测试(本次新增)

```rust
#[tokio::test]
async fn test_lsp_style_framing_read() {
    let payload = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
    let input = format!("Content-Length: {}\r\n\r\n{}", payload.len(), payload);
    let mut reader = tokio::io::BufReader::new(input.as_bytes());
    let msg = read_framed(&mut reader).await.unwrap();
    assert!(matches!(msg, JsonRpcMessage::Response(_)));
}

#[tokio::test]
async fn test_lsp_style_framing_write() {
    // spawn a fake MCP server that expects framed input
    let (transport, mut server_rx) = FakeStdioTransport::pair();
    transport.send(JsonRpcMessage::Request(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: RequestId::Num(1),
        method: "test".into(),
        params: None,
    })).await.unwrap();

    let received = server_rx.recv().await.unwrap();
    assert!(received.starts_with(b"Content-Length: "));
    assert!(received.contains(&b'\r'));
    assert!(received.contains(&b'\n'));
}
```

### 18.3 契约测试

```bash
cargo test --features mcp-contract-tests -p sakura-mcp
```

手动跑,需要真实的 MCP server 二进制在 PATH。覆盖:

- Framing 正确性
- request/response id 匹配
- notification 分发
- 并发请求(同一 connection 发 5 个请求,全部正确匹配)
- elicitation 响应
- timeout 行为

## 19. 本文档位置

- **调用方**:tool executor(03-tool-system.md)
- **权限**:05-permissions.md(MCP tool 通过 risk_overrides 进入权限链)
- **配置**:11-cli-config.md
- **流水线**:07-multi-agent.md

---

下一份文档(`07-multi-agent.md`)定义多 Agent 系统,含 canonical 6-phase、swarm 与 pipeline 分家。
