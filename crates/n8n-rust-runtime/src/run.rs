//! The per-execution context: one `Run` per flow call, carrying the env
//! (chat model, http client, prompts, uuid source, callbacks), the items
//! each node produced, the shared window memories, and the agent exchanges
//! the chat-history idiom reads back.
//!
//! The TS runtime's `Run.node` wrapper (which threads `$json` through a
//! closure and tracks the "current node" for exchange recording) is
//! generated-code plumbing; here the callers own the input item and pass the
//! node name explicitly, so the same state lives without the closure.

use std::collections::HashMap;

use serde_json::Value;

use crate::error::{FlowErrorAt, MessageError};
use crate::js::JsVal;
use crate::llm::ChatModel;
use crate::llm::Msg;
use crate::memory::WindowMemory;
use crate::prompts::PromptStore;

/// An HTTP request the httpRequest node makes. Headers are ordered pairs —
/// the wire form the tests assert.
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// A JSON body, serialized by the implementation.
    pub body: Option<Value>,
}

/// An HTTP response: the status plus the raw body text.
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// The transport the httpRequest node goes through. The production
/// implementation is whatever `FlowEnv` carries; the tests script it.
#[async_trait::async_trait]
pub trait HttpClient: Send + Sync {
    async fn request(&self, req: HttpRequest) -> Result<HttpResponse, String>;
}

/// The Callback node's receiver: invoked with the node's name and the
/// current item. A panic or a missing receiver never fails the flow —
/// the node passes its input through either way, mirroring the TS
/// `invokeCallback` on a missing callback.
pub trait FlowCallbacks: Send + Sync {
    fn on_callback(&self, node: &str, item: &Value);
}

/// Everything a flow run needs from its host.
pub struct FlowEnv<'a> {
    pub llm: &'a dyn ChatModel,
    pub http: &'a dyn HttpClient,
    pub prompts: &'a dyn PromptStore,
    /// Deterministic in tests; the production source is random.
    pub uuid: &'a (dyn Fn() -> String + Send + Sync),
    pub callbacks: Option<&'a dyn FlowCallbacks>,
    /// The OpenRouter credential the httpRequest node's `openRouterApi`
    /// auth attaches.
    pub openrouter_api_key: &'a str,
    /// Where OpenRouter-origin request URLs are rewritten to, so tests can
    /// point them at a fake.
    pub openrouter_base_url: Option<&'a str>,
    /// Sees every node's recorded item — the conformance harness's
    /// expression table exports them; production leaves it unset.
    pub observer: Option<&'a dyn FlowObserver>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    Start,
    Finish,
    Branch { taken: bool },
    Error,
    Join,
}

/// Sees every node's recorded item, in recording order.
pub trait FlowObserver: Send + Sync {
    fn on_record(&self, node: &'static str, item: &Value);
    fn on_event(
        &self,
        _node: &'static str,
        _id: Option<&'static str>,
        _synthetic: bool,
        _kind: EventKind,
    ) {
    }
}

/// One flow execution: the recorded items, the shared window memories and
/// the agent exchanges.
pub struct Run<'a> {
    flow: &'static str,
    env: &'a FlowEnv<'a>,
    items: HashMap<&'static str, Value>,
    memories: HashMap<String, WindowMemory>,
    /// The [Human, AI] pair each agent node recorded, for the chat-history
    /// idiom's load manager.
    exchanges: HashMap<&'static str, Vec<Msg>>,
}

impl<'a> Run<'a> {
    pub fn new(flow: &'static str, env: &'a FlowEnv<'a>) -> Self {
        Self {
            flow,
            env,
            items: HashMap::new(),
            memories: HashMap::new(),
            exchanges: HashMap::new(),
        }
    }

    pub fn env(&self) -> &'a FlowEnv<'a> {
        self.env
    }

    pub fn flow(&self) -> &'static str {
        self.flow
    }

    pub fn event(
        &self,
        node: &'static str,
        id: Option<&'static str>,
        synthetic: bool,
        kind: EventKind,
    ) {
        if let Some(observer) = self.env.observer {
            observer.on_event(node, id, synthetic, kind);
        }
    }

    /// Records a node's output item. Also how a node is registered with a
    /// representative output (the idiom's removed nodes).
    pub fn record(&mut self, node: &'static str, item: Value) {
        if let Some(observer) = self.env.observer {
            observer.on_record(node, &item);
        }
        self.items.insert(node, item);
    }

    /// A node's recorded item, as the flows read it. Reading a node that
    /// hasn't executed is n8n's error, verbatim.
    pub fn item(&self, node: &str) -> Result<JsVal, MessageError> {
        match self.items.get(node) {
            Some(item) => Ok(JsVal::Json(item.clone())),
            None => Err(MessageError(format!("Node '{node}' hasn't been executed"))),
        }
    }

    /// Whether a node already ran.
    pub fn executed(&self, node: &str) -> bool {
        self.items.contains_key(node)
    }

    /// Loads and parses a prompt file: the `PromptFile` as one item
    /// (`{heading: text-or-json}`). An empty path is n8n's error; a file
    /// the store can't produce is the store's.
    pub fn load_prompts(&self, path: &str) -> Result<Value, MessageError> {
        if path.trim().is_empty() {
            return Err(MessageError("Path is required".to_string()));
        }
        let file = self
            .env
            .prompts
            .file(path)
            .map_err(|error| MessageError(format!("File not found: {path}: {error}")))?;
        let mut out = serde_json::Map::new();
        for heading in file.headings() {
            let section = match file.text(heading) {
                Ok(text) => Value::String(text.to_string()),
                Err(_) => file
                    .json(heading)
                    .expect("a section is one or the other")
                    .clone(),
            };
            out.insert(heading.to_string(), section);
        }
        Ok(Value::Object(out))
    }

    pub fn uuid(&self) -> String {
        (self.env.uuid)()
    }

    /// The window memory for a session key, shared per run: the first
    /// window length requested wins, like the TS registry.
    pub fn memory(&mut self, session_key: &str, k: u32) -> &mut WindowMemory {
        self.memories
            .entry(session_key.to_string())
            .or_insert_with(|| WindowMemory::new(k as usize))
    }

    /// Records the [Human(text), AI(output)] pair an agent call produced,
    /// under the agent node's name. Empty text or output records nothing —
    /// n8n skips the memory save too.
    pub fn record_exchange(&mut self, node: &'static str, text: &str, output: &str) {
        if text.is_empty() || output.is_empty() {
            return;
        }
        self.exchanges.insert(
            node,
            vec![
                Msg::user(text.to_string()),
                Msg::assistant(output.to_string()),
            ],
        );
    }

    /// The pair `record_exchange` stored for `node`; empty when none.
    pub fn last_exchange(&self, node: &str) -> &[Msg] {
        self.exchanges.get(node).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The span a node runs inside: `info_span!("flow.node", target:
    /// "flows")`, the same target the backend's Sentry tracing filters.
    pub fn span(&self, node: &'static str) -> tracing::Span {
        tracing::info_span!(target: "flows", "flow.node", flow = self.flow, node)
    }

    /// Attributes a node's failure to the flow and node — the call-site
    /// counterpart of the TS `Run.node`'s FlowNodeError wrapping.
    pub fn attribute<T, E>(
        &self,
        node: &'static str,
        result: Result<T, E>,
    ) -> Result<T, crate::error::FlowError>
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        result.at(self.flow, node)
    }

    /// Invokes the Callback receiver when one is wired. A missing receiver
    /// is a pass-through; a panicking one never fails the flow.
    pub fn invoke_callback(&self, node: &'static str, item: &Value) {
        if let Some(callbacks) = self.env.callbacks {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                callbacks.on_callback(node, item)
            }));
        }
    }
}

/// The UUID fallback when the env's source is the default one. In the
/// production backend the env always carries a real source; the tests
/// inject deterministic values, so this stays simple.
pub fn random_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
