//! The OpenRouter chat-completions client (via rig) and the decisions
//! endpoint (via reqwest), wrapped in the retry policy the original
//! LangChain client used.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

/// A chat message, with the role names OpenAI-shaped APIs use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msg {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

impl Msg {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
        }
    }
}

/// The OpenRouter `/alpha/decisions` request: a model, a state object and a
/// questions object, plus the node-level option overrides.
#[derive(Debug, Clone)]
pub struct DecisionRequest {
    pub model: String,
    pub state: Value,
    pub questions: Value,
    pub options: DecisionOptions,
}

/// openRouterDecision@1's `options`: a per-node base URL and a timeout in
/// seconds (n8n's default is 60).
#[derive(Debug, Clone, Default)]
pub struct DecisionOptions {
    pub base_url: Option<String>,
    pub timeout_seconds: Option<f64>,
}

/// One tool the model may call, in the JSON Schema form `bindTools` sends.
#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// The tool's `parameters` JSON Schema.
    pub schema: Value,
}

/// A tool call the model made, in LangChain's AIMessage shape.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub args: Value,
}

/// A chat completion's raw response: the content (a string, content
/// blocks, or null) and any tool calls.
#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub content: Value,
    pub tool_calls: Vec<ToolCall>,
}

/// Why an LLM call failed. The retry decision mirrors the original client's
/// `onFailedAttempt`: no retry on 400, 401, 402, 403, 404, 405, 406, 407,
/// 409 — and on 429, which LangChain itself would retry but the original
/// wrapper turned into a fast, un-retried throw.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct LlmError {
    pub kind: ErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Http(u16),
    Timeout,
    Network,
    Decode,
}

impl LlmError {
    /// OpenRouter-specific constructor: only the `openrouter` feature's
    /// transports raise HTTP-status errors.
    #[cfg(feature = "openrouter")]
    fn http(status: u16, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Http(status),
            message: message.into(),
        }
    }

    /// Whether `with_retries` should try again after this failure.
    pub fn retryable(&self) -> bool {
        match self.kind {
            ErrorKind::Http(400 | 401 | 402 | 403 | 404 | 405 | 406 | 407 | 409 | 429) => false,
            ErrorKind::Http(_) | ErrorKind::Timeout | ErrorKind::Network => true,
            ErrorKind::Decode => false,
        }
    }
}

/// The calls every flow makes: a chat completion, a decision, and — for
/// the Tools Agent (a structured output parser) — a completion with tools.
/// `complete_with_tools` is a provided method that refuses, mirroring the
/// TS model's optional `bindTools`: a model without the capability fails
/// the parser path with n8n's message.
#[async_trait]
pub trait ChatModel: Send + Sync {
    async fn complete(&self, model: &str, msgs: &[Msg]) -> Result<String, LlmError>;
    async fn decide(&self, _req: &DecisionRequest) -> Result<Value, LlmError> {
        Err(LlmError {
            kind: ErrorKind::Decode,
            message: "Decision calls unavailable with this provider".into(),
        })
    }

    async fn complete_with_tools(
        &self,
        _model: &str,
        _msgs: &[Msg],
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, LlmError> {
        Err(LlmError {
            kind: ErrorKind::Decode,
            message: "Tools Agent requires Chat Model which supports Tools calling".to_string(),
        })
    }
}

/// How many times a call is attempted, how long the first retry waits, and
/// the per-call deadline. Attempts: 3, timeout: 60 s — the original
/// client's `maxRetries: 2` (plus the first attempt) and `timeout: 60000`.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub attempts: u32,
    pub base_delay: Duration,
    pub per_call_timeout: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 3,
            base_delay: Duration::from_millis(500),
            per_call_timeout: Duration::from_secs(60),
        }
    }
}

/// Runs `f` under the policy: each attempt wrapped in the per-call timeout,
/// exponential backoff between attempts, and no retry at all for
/// non-retryable failures. Each attempt opens an `llm.complete` span with
/// the model and attempt number, which Sentry shows as a child span of the
/// task transaction.
pub async fn with_retries<T, F, Fut>(
    policy: &RetryPolicy,
    model: &str,
    mut f: F,
) -> Result<T, LlmError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, LlmError>>,
{
    let mut attempt = 1;
    loop {
        let span = tracing::info_span!(
            target: "backend",
            "llm.complete",
            model = model,
            attempt,
        );
        let outcome = tokio::time::timeout(policy.per_call_timeout, f())
            .await
            .map_err(|_| LlmError {
                kind: ErrorKind::Timeout,
                message: format!(
                    "LLM call timed out after {} ms",
                    policy.per_call_timeout.as_millis()
                ),
            })
            .and_then(|result| result);
        match outcome {
            Ok(value) => {
                drop(span);
                return Ok(value);
            }
            Err(error) => {
                if attempt >= policy.attempts || !error.retryable() {
                    return Err(error);
                }
                let delay = policy.base_delay * (1 << (attempt - 1));
                tracing::warn!(
                    target = "backend",
                    attempt,
                    error = %error,
                    "LLM call failed, retrying"
                );
                drop(span);
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

/// The OpenRouter client: chat completions through rig's OpenAI-dialect wire
/// (the OpenRouter dialect's body rewrite is a no-op, so the request body is
/// exactly what n8n's LangChain client sent), and the decisions endpoint
/// through plain reqwest, which is not an OpenAI-shaped API.
///
/// The rig transport carries a middleware hook that flattens every
/// all-text content part array into a plain string: rig encodes system
/// messages as `[{"type":"text","text":…}]`, while the recordings pin n8n's
/// plain-string content. The hook is a no-op for any body without such
/// arrays, so it cannot change what a request says, only how it is spelled.
#[cfg(feature = "openrouter")]
pub struct RigOpenRouter {
    client: rig_core::providers::openai::OpenAI,
    http: reqwest::Client,
    base_url: String,
    policy: RetryPolicy,
}

/// The OpenRouter base shared by chat completions and decisions. Each
/// endpoint adds its own path suffix.
#[cfg(feature = "openrouter")]
pub const OPENROUTER_API_BASE: &str = "https://openrouter.ai/api";

#[cfg(feature = "openrouter")]
impl RigOpenRouter {
    /// Builds the client for `base_url` (the flow base, like
    /// `https://openrouter.ai/api` — a `/v1` suffix is appended) with the
    /// given key.
    pub fn new(base_url: &str, api_key: &str) -> Self {
        Self::with_policy(base_url, api_key, RetryPolicy::default())
    }

    pub fn with_policy(base_url: &str, api_key: &str, policy: RetryPolicy) -> Self {
        let chat_base = if base_url.trim_end_matches('/').ends_with("/v1") {
            base_url.trim_end_matches('/').to_string()
        } else {
            format!("{}/v1", base_url.trim_end_matches('/'))
        };
        let config = rig_core::providers::openai::OpenAIConfig::with_key(
            &rig_core::providers::openai::wire::OPENROUTER,
            api_key,
        )
        .with_base_url(chat_base);
        // The flattening hook runs at the transport boundary, after rig
        // encoded the body and before reqwest sends it.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTP client");
        let transport = rig_core::http_client::DynHttpClient::new(
            rig_reqwest::ReqwestClient::from(http.clone()),
        )
        .with_middleware(FlattenContentParts);
        Self {
            client: config.connect(transport),
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            policy,
        }
    }

    /// One chat completion with exactly these messages — no hidden preamble
    /// or memory handling, the callers own the message list.
    async fn complete_once(&self, model: &str, msgs: &[Msg]) -> Result<String, LlmError> {
        let mut history: Vec<_> = msgs.iter().map(|msg| msg.to_rig()).collect();
        let prompt = history.pop().expect("at least one message");
        let request = rig_core::completion::CompletionRequest::new(prompt).messages(history);
        let response = self
            .client
            .chat(model)
            .call(request)
            .await
            .map_err(|error| rig_error(&error))?;
        let text = response.text();
        if text.is_empty() {
            return Err(LlmError {
                kind: ErrorKind::Decode,
                message: "LLM response had no text content".to_string(),
            });
        }
        Ok(text)
    }

    /// One decision call: `POST {base}/alpha/decisions`. No retries, matching
    /// the TypeScript runtime. The node's `baseUrl` option (trimmed)
    /// must match the host's base URL, and the timeout defaults to 60 s.
    async fn decide_once(&self, req: &DecisionRequest) -> Result<Value, LlmError> {
        let base = req
            .options
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.base_url);
        if base.trim_end_matches('/') != self.base_url {
            return Err(LlmError {
                kind: ErrorKind::Decode,
                message: "Decision endpoint denied".into(),
            });
        }
        let url = format!("{}/alpha/decisions", self.base_url);
        let timeout =
            Duration::from_secs(req.options.timeout_seconds.unwrap_or(60.0).max(0.0) as u64);
        let response = self
            .http
            .post(&url)
            .timeout(timeout)
            .bearer_auth(self.api_key())
            .header("Accept", "application/json")
            .json(&serde_json::json!({
                "model": req.model,
                "state": req.state,
                "questions": req.questions,
            }))
            .send()
            .await
            .map_err(|error| network_error(&error))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(LlmError::http(
                status.as_u16(),
                format!(
                    "OpenRouter decision request failed with status {}: {body}",
                    status.as_u16()
                ),
            ));
        }
        let decision: Value = response.json().await.map_err(|error| LlmError {
            kind: ErrorKind::Decode,
            message: format!("decision response is not JSON: {error}"),
        })?;
        Ok(decision)
    }

    /// One completion with tools, in the LangChain `bindTools` wire shape:
    /// `POST {base}/v1/chat/completions` with a `tools` array and the plain
    /// role/content messages. The response's content and tool calls come
    /// back as the `ChatResponse` the Tools Agent parses.
    async fn complete_with_tools_once(
        &self,
        model: &str,
        msgs: &[Msg],
        tools: &[ToolDef],
    ) -> Result<ChatResponse, LlmError> {
        let url = format!("{}/v1/chat/completions", self.base_url);
        let messages: Vec<Value> = msgs
            .iter()
            .map(|msg| serde_json::json!({ "role": msg.role.as_str(), "content": msg.content }))
            .collect();
        let tools_json: Vec<Value> = tools
            .iter()
            .map(|tool| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.schema,
                    },
                })
            })
            .collect();
        let response = self
            .http
            .post(&url)
            .bearer_auth(self.api_key())
            .json(&serde_json::json!({
                "model": model,
                "messages": messages,
                "tools": tools_json,
            }))
            .send()
            .await
            .map_err(|error| network_error(&error))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(LlmError::http(
                status.as_u16(),
                format!(
                    "OpenAI request failed with status {}: {body}",
                    status.as_u16()
                ),
            ));
        }
        let body: Value = response.json().await.map_err(|error| LlmError {
            kind: ErrorKind::Decode,
            message: format!("completion response is not JSON: {error}"),
        })?;
        let message = &body["choices"][0]["message"];
        let content = message.get("content").cloned().unwrap_or(Value::Null);
        let mut tool_calls = Vec::new();
        if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let name = call["function"]["name"].as_str().unwrap_or_default();
                let args_text = call["function"]["arguments"].as_str().unwrap_or("{}");
                let args: Value = serde_json::from_str(args_text).map_err(|e| LlmError {
                    kind: ErrorKind::Decode,
                    message: e.to_string(),
                })?;
                tool_calls.push(ToolCall {
                    name: name.to_string(),
                    args,
                });
            }
        }
        Ok(ChatResponse {
            content,
            tool_calls,
        })
    }

    fn api_key(&self) -> &str {
        self.client.config().api_key.expose()
    }
}

#[cfg(feature = "openrouter")]
#[async_trait]
impl ChatModel for RigOpenRouter {
    async fn complete(&self, model: &str, msgs: &[Msg]) -> Result<String, LlmError> {
        with_retries(&self.policy, model, || async {
            self.complete_once(model, msgs).await
        })
        .await
    }

    async fn decide(&self, req: &DecisionRequest) -> Result<Value, LlmError> {
        self.decide_once(req).await
    }

    async fn complete_with_tools(
        &self,
        model: &str,
        msgs: &[Msg],
        tools: &[ToolDef],
    ) -> Result<ChatResponse, LlmError> {
        with_retries(&self.policy, model, || async {
            self.complete_with_tools_once(model, msgs, tools).await
        })
        .await
    }
}

#[cfg(feature = "openrouter")]
impl Msg {
    fn to_rig(&self) -> rig_core::completion::message::Message {
        match self.role {
            Role::System => rig_core::completion::message::Message::system(&self.content),
            Role::User => rig_core::completion::message::Message::user(&self.content),
            Role::Assistant => rig_core::completion::message::Message::assistant(&self.content),
        }
    }
}

/// The transport hook that flattens every all-text content part array into
/// the plain string n8n sent.
#[cfg(feature = "openrouter")]
struct FlattenContentParts;

#[cfg(feature = "openrouter")]
impl rig_core::http_client::middleware::HttpMiddleware for FlattenContentParts {
    fn before_request_body<'a>(
        &'a self,
        _exchange: rig_core::http_client::middleware::Exchange<'a>,
        _headers: &'a rig_core::http_client::HeaderMap,
        body: bytes::Bytes,
    ) -> rig_core::wasm_compat::WasmBoxedFuture<
        'a,
        Result<bytes::Bytes, rig_core::http_client::Error>,
    > {
        Box::pin(async move { Ok(flatten_content_arrays(body)) })
    }
}

/// Rewrites every message content that is an array of `{"type":"text"}`
/// parts into the joined plain string — the same normalization rig's
/// Perplexity dialect applies, restricted to all-text arrays so nothing else
/// changes shape.
#[cfg(feature = "openrouter")]
fn flatten_content_arrays(body: bytes::Bytes) -> bytes::Bytes {
    let Ok(mut value) = serde_json::from_slice::<Value>(body.as_ref()) else {
        return body;
    };
    let Some(messages) = value.get_mut("messages").and_then(Value::as_array_mut) else {
        return body;
    };
    let mut changed = false;
    for message in messages {
        let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let all_text = parts.iter().all(|part| {
            part.get("type").and_then(Value::as_str) == Some("text")
                && part.get("text").is_some_and(Value::is_string)
        });
        if all_text {
            let joined = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(map) = message.as_object_mut() {
                map.insert("content".to_string(), Value::String(joined));
            }
            changed = true;
        }
    }
    if changed {
        serde_json::to_vec(&value)
            .map(bytes::Bytes::from)
            .unwrap_or(body)
    } else {
        body
    }
}

/// Maps a rig failure to our error kind: a provider reply keeps its HTTP
/// status; a transport failure without a reply splits into timeout vs
/// network by what reqwest reported.
#[cfg(feature = "openrouter")]
fn rig_error(error: &rig_core::error::ProviderError) -> LlmError {
    if let Some(status) = error.provider_response_status() {
        let code = status.as_u16();
        return LlmError::http(
            code,
            format!("OpenAI request failed with status {code}: {error}"),
        );
    }
    match error {
        rig_core::error::ProviderError::Http(transport) => transport_error(transport),
        _ => LlmError {
            kind: ErrorKind::Network,
            message: error.to_string(),
        },
    }
}

/// Splits a transport error into timeout vs network. rig's `Error` keeps
/// reqwest's error as its source; walk down to the reqwest layer for the
/// `is_timeout` classification.
#[cfg(feature = "openrouter")]
fn transport_error(transport: &rig_core::http_client::Error) -> LlmError {
    let mut source: Option<&(dyn std::error::Error + 'static)> =
        Some(transport as &(dyn std::error::Error + 'static));
    while let Some(error) = source {
        if let Some(reqwest_error) = error.downcast_ref::<reqwest::Error>() {
            return if reqwest_error.is_timeout() {
                LlmError {
                    kind: ErrorKind::Timeout,
                    message: transport.to_string(),
                }
            } else {
                network_error(reqwest_error)
            };
        }
        source = error.source();
    }
    LlmError {
        kind: ErrorKind::Network,
        message: transport.to_string(),
    }
}

#[cfg(feature = "openrouter")]
fn network_error(error: &reqwest::Error) -> LlmError {
    LlmError {
        kind: if error.is_timeout() {
            ErrorKind::Timeout
        } else {
            ErrorKind::Network
        },
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A policy with no waiting, so retry tests run fast. Each attempt can
    /// take at most the tiny timeout.
    fn fast_policy() -> RetryPolicy {
        RetryPolicy {
            attempts: 3,
            base_delay: Duration::ZERO,
            per_call_timeout: Duration::from_secs(60),
        }
    }

    async fn run_retries(failures: Vec<LlmError>) -> (u32, Result<(), LlmError>) {
        // Shared owned state, so the closure's async block is 'static.
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let queue = std::sync::Arc::new(std::sync::Mutex::new(failures.into_iter()));
        let calls_in = calls.clone();
        let result = with_retries(&fast_policy(), "m", move || {
            let calls = calls_in.clone();
            let queue = queue.clone();
            async move {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                match queue.lock().unwrap().next() {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            }
        })
        .await;
        (calls.load(std::sync::atomic::Ordering::SeqCst), result)
    }

    fn http_error(status: u16) -> LlmError {
        LlmError {
            kind: ErrorKind::Http(status),
            message: format!("status {status}"),
        }
    }

    #[tokio::test]
    async fn rate_limit_is_not_retried() {
        let (calls, result) = run_retries(vec![http_error(429)]).await;
        assert_eq!(calls, 1);
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn bad_request_is_not_retried() {
        let (calls, result) = run_retries(vec![http_error(400)]).await;
        assert_eq!(calls, 1);
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn server_error_retries_up_to_three_attempts() {
        let (calls, result) = run_retries(vec![
            http_error(500),
            http_error(500),
            http_error(500),
            http_error(500),
        ])
        .await;
        assert_eq!(calls, 3);
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn server_error_then_success_recovers() {
        let (calls, result) = run_retries(vec![http_error(503)]).await;
        assert_eq!(calls, 2);
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn timeout_is_retried() {
        let (calls, result) = run_retries(vec![LlmError {
            kind: ErrorKind::Timeout,
            message: "timed out".into(),
        }])
        .await;
        assert_eq!(calls, 2);
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn decode_error_is_not_retried() {
        let (calls, result) = run_retries(vec![LlmError {
            kind: ErrorKind::Decode,
            message: "no text".into(),
        }])
        .await;
        assert_eq!(calls, 1);
        assert!(result.is_err());
    }

    #[cfg(feature = "openrouter")]
    #[test]
    fn flattens_system_content_array() {
        let body = br#"{"model":"m","messages":[{"role":"system","content":[{"type":"text","text":"Sample message."}]},{"role":"user","content":"hi"}]}"#;
        let flattened = flatten_content_arrays(bytes::Bytes::from_static(body));
        let value: Value = serde_json::from_slice(&flattened).expect("still JSON");
        assert_eq!(
            value["messages"][0]["content"],
            Value::String("Sample message.".to_string())
        );
        assert_eq!(value["messages"][1]["content"], Value::String("hi".into()));
    }

    #[cfg(feature = "openrouter")]
    #[test]
    fn leaves_non_text_parts_alone() {
        let body = br#"{"messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"x"}}]}]}"#;
        let flattened = flatten_content_arrays(bytes::Bytes::from_static(body));
        let value: Value = serde_json::from_slice(&flattened).expect("still JSON");
        assert!(value["messages"][0]["content"].is_array());
    }
}
