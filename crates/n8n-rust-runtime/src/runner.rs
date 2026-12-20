//! Shared JSON protocol for generated and project-supplied runners.
use crate::{
    FlowError,
    contract::FlowMeta,
    offline::Offline,
    prompts::{EmbeddedPrompts, FsPrompts, PromptStore},
    run::{EventKind, FlowEnv, FlowObserver},
    testing::{FakeOpenRouter, Recorded, Scripted},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::sync::Mutex;

pub const PROTOCOL: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub protocol: u32,
    pub request_id: String,
    pub generation: String,
    pub executable: String,
    pub action: Action,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Metadata,
    Validate {
        slug: String,
        input: Value,
    },
    Execute {
        slug: String,
        input: Value,
        #[serde(default)]
        prompt_root: Option<std::path::PathBuf>,
        #[serde(default)]
        trace: bool,
    },
    ExecuteLive {
        slug: String,
        input: Value,
        prompt_root: std::path::PathBuf,
        #[serde(default)]
        trace: bool,
    },
    Replay {
        slug: String,
        input: Value,
        responses: Vec<Scripted>,
        #[serde(default)]
        trace: bool,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Output {
        value: Value,
    },
    Failure {
        flow: String,
        node: String,
        message: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResultBody {
    Metadata {
        flows: Value,
    },
    Valid {
        input: Value,
    },
    Executed {
        outcome: Outcome,
        requests: Vec<Recorded>,
        script_error: Option<String>,
        trace: Vec<String>,
        #[serde(default)]
        events: Vec<TraceEvent>,
    },
    Rejected {
        message: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Reply {
    pub protocol: u32,
    pub request_id: String,
    pub generation: String,
    pub executable: String,
    pub body: ResultBody,
}

pub trait Registry {
    fn metadata(&self) -> &'static [FlowMeta];
    fn defaults(&self, slug: &str) -> Option<Value>;
    fn validate(&self, slug: &str, value: &Value) -> Result<(), FlowError>;
    fn prompts(&self) -> Result<EmbeddedPrompts, crate::prompts::PromptError>;
    fn run(
        &self,
        slug: &str,
        value: Value,
        env: &FlowEnv<'_>,
    ) -> impl Future<Output = Result<Value, FlowError>>;
}

#[derive(Default)]
struct Trace {
    nodes: Mutex<Vec<String>>,
    events: Mutex<Vec<TraceEvent>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TraceEvent {
    pub node: String,
    pub node_id: Option<String>,
    pub synthetic: bool,
    #[serde(flatten)]
    pub event: EventKind,
}
impl FlowObserver for Trace {
    fn on_record(&self, node: &'static str, _: &Value) {
        let mut events = self.nodes.lock().expect("trace lock");
        if events.len() < 1024 {
            events.push(node.chars().take(256).collect());
        }
    }
    fn on_event(
        &self,
        node: &'static str,
        id: Option<&'static str>,
        synthetic: bool,
        kind: EventKind,
    ) {
        let mut events = self.events.lock().expect("event lock");
        if events.len() < 1024 {
            events.push(TraceEvent {
                node: node.chars().take(256).collect(),
                node_id: id.map(|id| id.chars().take(128).collect()),
                synthetic,
                event: kind,
            });
        }
    }
}

fn rejected(message: impl Into<String>) -> ResultBody {
    ResultBody::Rejected {
        message: message.into(),
    }
}

pub async fn dispatch(
    registry: &impl Registry,
    generation: &str,
    executable: &str,
    request: Request,
) -> Reply {
    let body = if request.protocol != PROTOCOL
        || request.generation != generation
        || request.executable != executable
    {
        rejected("Runner protocol or build identity mismatch")
    } else {
        dispatch_action(registry, request.action).await
    };
    Reply {
        protocol: PROTOCOL,
        request_id: request.request_id,
        generation: generation.into(),
        executable: executable.into(),
        body,
    }
}

async fn dispatch_action(registry: &impl Registry, action: Action) -> ResultBody {
    let (slug, input, responses, prompt_root, trace, validate_only, live) = match action {
        Action::Metadata => {
            return ResultBody::Metadata {
                flows: json!(registry.metadata()),
            };
        }
        Action::Validate { slug, input } => (slug, input, None, None, false, true, false),
        Action::Execute {
            slug,
            input,
            prompt_root,
            trace,
        } => (slug, input, None, prompt_root, trace, false, false),
        Action::ExecuteLive {
            slug,
            input,
            prompt_root,
            trace,
        } => (slug, input, None, Some(prompt_root), trace, false, true),
        Action::Replay {
            slug,
            input,
            responses,
            trace,
        } => (slug, input, Some(responses), None, trace, false, false),
    };
    let Some(defaults) = registry.defaults(&slug) else {
        return rejected(format!("Unknown compiled flow {slug}"));
    };
    let (Value::Object(mut resolved), Value::Object(input)) = (defaults, input) else {
        return rejected("Expected an input object");
    };
    resolved.extend(input);
    let input = Value::Object(resolved);
    if let Err(error) = registry.validate(&slug, &input) {
        return rejected(error.to_string());
    }
    if validate_only {
        return ResultBody::Valid { input };
    }
    let prompts: Box<dyn PromptStore> = if let Some(root) = prompt_root {
        if !root.is_absolute() || !root.is_dir() {
            return rejected("Expected an absolute prompt directory");
        }
        Box::new(FsPrompts::new(root))
    } else {
        match registry.prompts() {
            Ok(prompts) => Box::new(prompts),
            Err(error) => return rejected(error.to_string()),
        }
    };
    let offline = Offline::default();
    let uuid = offline.uuid_source();
    let mut env = offline.env(prompts.as_ref(), &uuid);
    #[cfg(not(feature = "openrouter"))]
    if live {
        return rejected("This runner was built without live OpenRouter support");
    }
    #[cfg(feature = "openrouter")]
    let live_services = if live {
        let Ok(key) = std::env::var("N8N_RUST_RUNNER_OPENROUTER_KEY") else {
            return rejected("OpenRouter credentials are missing from the runner environment");
        };
        let base = std::env::var("N8N_RUST_RUNNER_OPENROUTER_BASE")
            .unwrap_or_else(|_| crate::llm::OPENROUTER_API_BASE.to_owned());
        let model = crate::llm::RigOpenRouter::new(&base, &key);
        Some((
            key,
            base,
            model,
            crate::nodes::http::ReqwestHttpClient::new(),
        ))
    } else {
        None
    };
    #[cfg(feature = "openrouter")]
    if let Some((key, base, model, http)) = &live_services {
        env.llm = model;
        env.http = http;
        env.uuid = &crate::run::random_uuid;
        env.openrouter_base_url = Some(base);
        env.openrouter_api_key = key;
    }
    let fake = responses.map(FakeOpenRouter::offline);
    let http = fake.as_ref().map(FakeOpenRouter::http_client);
    if let (Some(fake), Some(http)) = (&fake, &http) {
        env.llm = fake;
        env.http = http;
        env.openrouter_base_url = Some(&fake.base_url);
        env.openrouter_api_key = "scripted";
    }
    let events = Trace::default();
    if trace {
        env.observer = Some(&events);
    }
    let outcome = match registry.run(&slug, input, &env).await {
        Ok(value) => Outcome::Output { value },
        Err(error) => Outcome::Failure {
            flow: error.flow.into(),
            node: error.node.into(),
            message: error.to_string(),
        },
    };
    let (requests, script_error) = match fake {
        Some(fake) => (fake.requests_normalized().await, fake.verify().err()),
        None => (Vec::new(), None),
    };
    ResultBody::Executed {
        outcome,
        requests,
        script_error,
        trace: events.nodes.into_inner().expect("trace lock"),
        events: events.events.into_inner().expect("event lock"),
    }
}

/// The executable reads exactly one request and writes exactly one reply.
pub async fn serve(registry: &impl Registry, generation: &str, executable: &str) -> io::Result<()> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    io::stdin().take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("Runner input exceeded 8 MiB"));
    }
    let request = serde_json::from_slice(&bytes)?;
    let reply = dispatch(registry, generation, executable, request).await;
    serde_json::to_writer(io::stdout().lock(), &reply)?;
    Ok(())
}
