//! The fake OpenRouter for the conformance replay: an axum server bound to
//! `127.0.0.1:0` that serves the two endpoints the flows call —
//! `POST /api/v1/chat/completions` and `POST /api/alpha/decisions` — from a
//! scripted queue, one response per request in arrival order. Every request
//! it sees is recorded as `{ path, body }`; the recordings are what the
//! replay compares, after normalization.
//!
//! This is the Rust port of `tools/conformance/fake-openrouter.ts`,
//! so both harnesses fail identically on a scenario bug: a scripted `path`
//! that doesn't match the actual request, or a request the scenario didn't
//! script, replies 500.

use std::sync::{Arc, Mutex};

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Load a consumer-selected file without assuming a workspace layout.
pub fn read_fixture<T: serde::de::DeserializeOwned>(
    path: impl AsRef<std::path::Path>,
) -> std::io::Result<T> {
    Ok(serde_json::from_reader(std::fs::File::open(path)?)?)
}

/// A scenario input file: `scenarios/<flow>/<name>.scenario.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    /// The Inputs overrides handed to the flow (merged over its defaults).
    pub inputs: Value,
    /// The scripted fake-server queue, consumed in request order. `path`
    /// (when set) is checked against the actual request path.
    pub responses: Vec<ScriptedSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptedSource {
    pub path: Option<String>,
    pub status: Option<u16>,
    pub body: Option<Value>,
}

/// A generated recording: `recordings/<flow>/<name>.recording.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recording {
    /// sha256 of the flow's `.n8n.json` at record time; the replay fails
    /// on drift.
    #[serde(rename = "flowSha256")]
    #[allow(dead_code)]
    pub flow_sha256: String,
    /// The fake-server requests in arrival order, normalized.
    pub requests: Vec<Recorded>,
    /// Either the successful output, or the failing node.
    pub result: RecordingResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordingResult {
    pub output: Option<Value>,
    pub error: Option<RecordingError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordingError {
    pub node: String,
}

/// One request the fake saw, with the normalized body — the shape the
/// recordings store and the replay asserts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub body: Option<Value>,
}

/// One scripted reply: an optional expected path, a status code and a body.
pub type Scripted = ScriptedSource;

impl Drop for FakeOpenRouter {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort()
        }
    }
}

#[derive(Clone)]
struct FakeState {
    /// The scripted queue's cursor and the requests seen so far.
    inner: Arc<Mutex<FakeInner>>,
}

struct FakeInner {
    next: usize,
    scripted: Vec<Scripted>,
    requests: Vec<(String, Option<Value>)>,
}

impl FakeState {
    /// Answers one POST: record the request, then serve the next scripted
    /// response. A missing script or a path mismatch is a loud 500.
    async fn answer(&self, path: String, body: Option<Value>) -> (StatusCode, Json<Value>) {
        let mut inner = self.inner.lock().expect("fake lock");
        inner.requests.push((path.clone(), body));
        let scripted = inner.scripted.get(inner.next).cloned();
        inner.next += 1;
        match scripted {
            None => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": "script exhausted"})),
            ),
            Some(scripted) => {
                if let Some(expected) = &scripted.path
                    && *expected != path
                {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({
                            "error": format!(
                                "script path mismatch: expected {expected}, got {path}"
                            )
                        })),
                    );
                }
                let status =
                    StatusCode::from_u16(scripted.status.unwrap_or(200)).unwrap_or(StatusCode::OK);
                (
                    status,
                    Json(scripted.body.clone().unwrap_or(serde_json::json!({}))),
                )
            }
        }
    }
}

async fn chat_completions(
    State(state): State<FakeState>,
    body: Option<Json<Value>>,
) -> (StatusCode, Json<Value>) {
    let path = "/api/v1/chat/completions".to_string();
    state.answer(path, body.map(|Json(value)| value)).await
}

async fn decisions(
    State(state): State<FakeState>,
    body: Option<Json<Value>>,
) -> (StatusCode, Json<Value>) {
    let path = "/api/alpha/decisions".to_string();
    state.answer(path, body.map(|Json(value)| value)).await
}

async fn images(
    State(state): State<FakeState>,
    body: Option<Json<Value>>,
) -> (StatusCode, Json<Value>) {
    let path = "/api/v1/images".to_string();
    state.answer(path, body.map(|Json(value)| value)).await
}

/// The running fake server. Dropping the handle stops the server.
pub struct FakeOpenRouter {
    pub base_url: String,
    state: FakeState,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl FakeOpenRouter {
    /// An in-process scripted provider with no network listener.
    pub fn offline(scripted: Vec<Scripted>) -> Self {
        Self {
            base_url: "https://openrouter.ai/api".into(),
            state: FakeState {
                inner: Arc::new(Mutex::new(FakeInner {
                    next: 0,
                    scripted,
                    requests: Vec::new(),
                })),
            },
            handle: None,
        }
    }

    /// Starts the fake on `127.0.0.1:0` with a scripted queue.
    pub async fn start(scripted: Vec<Scripted>) -> Self {
        let state = FakeState {
            inner: Arc::new(Mutex::new(FakeInner {
                next: 0,
                scripted,
                requests: Vec::new(),
            })),
        };
        let app = Router::new()
            .route("/api/v1/chat/completions", post(chat_completions))
            .route("/api/alpha/decisions", post(decisions))
            .route("/api/v1/images", post(images))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake server");
        let port = listener.local_addr().expect("port").port();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("fake server error");
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}/api"),
            state,
            handle: Some(handle),
        }
    }

    /// Every request seen, in the recording's normalized form.
    pub async fn requests_normalized(&self) -> Vec<Recorded> {
        let raw = self.state.inner.lock().expect("fake lock").requests.clone();
        raw.into_iter()
            .map(|(path, body)| Recorded {
                path: path.clone(),
                body: body.as_ref().map(|body| {
                    if path == "/api/v1/chat/completions" {
                        normalize(body)
                    } else {
                        sort_keys(body)
                    }
                }),
            })
            .collect()
    }

    pub fn verify(&self) -> Result<(), String> {
        let inner = self.state.inner.lock().expect("fake lock");
        for (i, (path, _)) in inner.requests.iter().enumerate() {
            let script = inner
                .scripted
                .get(i)
                .ok_or_else(|| format!("script exhausted at request {}", i + 1))?;
            if let Some(expected) = &script.path
                && path != expected
            {
                return Err(format!("request {} expected {expected}, got {path}", i + 1));
            }
        }
        let unused = inner.scripted.len() - inner.next;
        if unused > 0 {
            return Err(format!("{unused} unused responses"));
        }
        Ok(())
    }
    /// Stops the server.
    pub async fn close(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }

    /// An in-process `HttpClient` sharing the fake's scripted queue and
    /// request log: the httpRequest node's transport for the replay. The
    /// URL's path (already rewritten through `openrouter_base_url`) selects
    /// the recorded path; the JSON body is recorded verbatim; the scripted
    /// status and body come back as the response, so non-2xx statuses fail
    /// the node exactly like a real transport.
    pub fn http_client(&self) -> FakeHttpClient {
        FakeHttpClient {
            inner: Arc::clone(&self.state.inner),
            base_url: self.base_url.clone(),
        }
    }
}

/// The in-process `HttpClient` over the fake's state ([`FakeOpenRouter::http_client`]).
pub struct FakeHttpClient {
    inner: Arc<Mutex<FakeInner>>,
    base_url: String,
}

#[async_trait::async_trait]
impl crate::run::HttpClient for FakeHttpClient {
    async fn request(
        &self,
        req: crate::run::HttpRequest,
    ) -> Result<crate::run::HttpResponse, String> {
        if !req
            .url
            .strip_prefix(&self.base_url)
            .is_some_and(|path| path.starts_with('/'))
        {
            return Err("Scripted HTTP destination denied".into());
        }
        // The URL is the rewritten origin + path; only the path is the
        // recording's identity.
        let path = req
            .url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .map(|(_, path)| format!("/{path}"))
            .unwrap_or_else(|| req.url.clone());
        let mut inner = self.inner.lock().expect("fake lock");
        inner.requests.push((path.clone(), req.body));
        let scripted = inner.scripted.get(inner.next).cloned();
        inner.next += 1;
        match scripted {
            None => Err("script exhausted".to_string()),
            Some(scripted) => {
                if let Some(expected) = &scripted.path
                    && *expected != path
                {
                    return Err(format!(
                        "script path mismatch: expected {expected}, got {path}"
                    ));
                }
                Ok(crate::run::HttpResponse {
                    status: scripted.status.unwrap_or(200),
                    body: serde_json::to_string(
                        &scripted
                            .body
                            .clone()
                            .unwrap_or_else(|| serde_json::json!({})),
                    )
                    .unwrap_or_default(),
                })
            }
        }
    }
}

#[async_trait::async_trait]
impl crate::llm::ChatModel for FakeOpenRouter {
    async fn complete(
        &self,
        model: &str,
        msgs: &[crate::llm::Msg],
    ) -> Result<String, crate::llm::LlmError> {
        let reply = self.chat(model, msgs, None).await?;
        let text = reply.content.as_str().unwrap_or_default();
        if text.is_empty() {
            return Err(decode("LLM response had no text content"));
        }
        Ok(text.to_owned())
    }

    async fn decide(
        &self,
        req: &crate::llm::DecisionRequest,
    ) -> Result<Value, crate::llm::LlmError> {
        if req.options.base_url.as_deref().is_some_and(|url| {
            let url = url.trim().trim_end_matches('/');
            !url.is_empty() && url != self.base_url
        }) {
            return Err(decode("Decision endpoint denied"));
        }
        self.reply(
            "/api/alpha/decisions",
            serde_json::json!({"model":req.model,"state":req.state,"questions":req.questions}),
        )
        .await
    }

    async fn complete_with_tools(
        &self,
        model: &str,
        msgs: &[crate::llm::Msg],
        tools: &[crate::llm::ToolDef],
    ) -> Result<crate::llm::ChatResponse, crate::llm::LlmError> {
        self.chat(model, msgs, Some(tools)).await
    }
}

fn decode(message: impl Into<String>) -> crate::llm::LlmError {
    crate::llm::LlmError {
        kind: crate::llm::ErrorKind::Decode,
        message: message.into(),
    }
}

impl FakeOpenRouter {
    async fn reply(&self, path: &str, body: Value) -> Result<Value, crate::llm::LlmError> {
        let (status, Json(value)) = self.state.answer(path.into(), Some(body)).await;
        if !status.is_success() {
            return Err(crate::llm::LlmError {
                kind: crate::llm::ErrorKind::Http(status.as_u16()),
                message: format!("Scripted provider returned HTTP {status}"),
            });
        }
        Ok(value)
    }

    async fn chat(
        &self,
        model: &str,
        msgs: &[crate::llm::Msg],
        tools: Option<&[crate::llm::ToolDef]>,
    ) -> Result<crate::llm::ChatResponse, crate::llm::LlmError> {
        use crate::llm::{ChatResponse, RetryPolicy, ToolCall, with_retries};
        use serde_json::json;
        let messages: Vec<_> = msgs
            .iter()
            .map(|message| json!({"role":message.role.as_str(),"content":message.content}))
            .collect();
        let mut body = json!({"model":model,"messages":messages});
        if let Some(tools) = tools {
            body["tools"] = json!(
                tools
                    .iter()
                    .map(|tool| json!({"type":"function","function":{
                        "name":tool.name,"description":tool.description,"parameters":tool.schema
                    }}))
                    .collect::<Vec<_>>()
            );
        }
        let policy = RetryPolicy {
            base_delay: std::time::Duration::ZERO,
            ..RetryPolicy::default()
        };
        let response = with_retries(&policy, model, || {
            self.reply("/api/v1/chat/completions", body.clone())
        })
        .await?;
        let message = response
            .pointer("/choices/0/message")
            .ok_or_else(|| decode("Missing chat completion message"))?;
        let mut tool_calls = Vec::new();
        if let Some(calls) = message["tool_calls"].as_array() {
            for call in calls {
                let function = &call["function"];
                let name = function["name"]
                    .as_str()
                    .ok_or_else(|| decode("Missing tool name"))?;
                let args = function["arguments"]
                    .as_str()
                    .ok_or_else(|| decode("Missing tool arguments"))?;
                tool_calls.push(ToolCall {
                    name: name.into(),
                    args: serde_json::from_str(args).map_err(|error| decode(error.to_string()))?,
                });
            }
        }
        Ok(ChatResponse {
            content: message["content"].clone(),
            tool_calls,
        })
    }
}

/// Normalizes a chat-completions request body for recording/replay
/// comparison: keeps the fields that reflect behaviour — model, messages,
/// tools and the sampling options — and sorts keys so deep-equal
/// comparisons are order-insensitive.
pub fn normalize(body: &Value) -> Value {
    let Some(record) = body.as_object() else {
        return body.clone();
    };
    let mut keep = serde_json::Map::new();
    for key in [
        "model",
        "messages",
        "tools",
        "tool_choice",
        "temperature",
        "max_tokens",
    ] {
        if let Some(value) = record.get(key) {
            keep.insert(key.to_string(), value.clone());
        }
    }
    sort_keys(&Value::Object(keep))
}

/// Recursively sorts object keys, so JSON key order never breaks a diff.
pub fn sort_keys(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sort_keys).collect()),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                sorted.insert(key.clone(), sort_keys(&map[key]));
            }
            Value::Object(sorted)
        }
        other => other.clone(),
    }
}
