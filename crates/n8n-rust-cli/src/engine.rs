//! Explicit n8n transport. Hosted execution and management use separate requests.
use crate::{
    error::CliError,
    project::{Flow, Project},
};
use reqwest::{Client, Url, header::HeaderMap};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Engine {
    Rust,
    N8n,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseShape {
    SingleItemArray,
    Object,
    FullArray,
}

pub(crate) fn endpoint(host: &str, segments: &[&str]) -> Result<Url, CliError> {
    let mut url = Url::parse(host).map_err(|_| CliError::message("Invalid n8n host URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(CliError::message(
            "Expected an HTTP(S) n8n base URL without credentials, query or fragment",
        ));
    }
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| CliError::message("Invalid n8n base URL"))?;
        path.pop_if_empty();
        for segment in segments {
            if segment.is_empty()
                || matches!(*segment, "." | "..")
                || !segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'~'))
            {
                return Err(CliError::message("Invalid n8n route segment"));
            }
            path.push(segment);
        }
    }
    Ok(url)
}

pub(crate) fn client(timeout: Duration) -> Result<Client, CliError> {
    Client::builder()
        .no_proxy()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| CliError::Http("Cannot create n8n HTTP client".into()))
}

pub(crate) async fn bounded_json(mut response: reqwest::Response) -> Result<Value, CliError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if error.is_timeout() {
            CliError::Http("n8n response timed out".into())
        } else {
            CliError::Http("Cannot read n8n response".into())
        }
    })? {
        if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err(CliError::Http("n8n response exceeded 8 MiB".into()));
        }
        bytes.extend(chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| CliError::Http("n8n returned invalid JSON".into()))
}

pub(crate) struct Hosted {
    url: Url,
    client: Client,
    shape: ResponseShape,
}

impl Hosted {
    pub(crate) fn prepare(project: &Project, flow: &Flow) -> Result<Self, CliError> {
        let route = flow
            .webhook
            .as_deref()
            .ok_or_else(|| CliError::message("Flow has no configured webhook"))?;
        let shape = flow
            .webhook_response
            .ok_or_else(|| CliError::message("Declare webhook_response for this flow"))?;
        let (host, timeout) = project.hosted()?;
        let mut segments = vec!["webhook"];
        segments.extend(route.split('/'));
        Ok(Self {
            url: endpoint(host, &segments)?,
            client: client(timeout)?,
            shape,
        })
    }

    pub(crate) async fn execute(&self, project: &Project, input: &Value, trace: bool) -> Value {
        let start = Instant::now();
        let reply = self.client.post(self.url.clone()).json(input).send().await;
        let mut result = json!({"status":"incomplete","revision":null,"promptIdentity":null,"trace":{"available":false,"reason":if trace {"Hosted details unavailable"} else {"Trace was not requested"}}});
        match reply {
            Ok(response) => {
                let execution = identifier(response.headers(), "x-n8n-execution-id", 128);
                result["revision"] = json!(fingerprint(response.headers(), "x-n8n-rust-revision"));
                result["promptIdentity"] =
                    json!(fingerprint(response.headers(), "x-n8n-rust-prompt"));
                result["executionId"] = json!(execution);
                if response.status().is_success() {
                    match bounded_json(response)
                        .await
                        .and_then(|payload| shape(payload, self.shape))
                    {
                        Ok(value) => {
                            result["status"] = "success".into();
                            result["output"] = value;
                        }
                        Err(error) => result["error"] = error.to_string().into(),
                    }
                } else {
                    result["error"] =
                        format!("n8n webhook returned HTTP {}", response.status().as_u16()).into();
                }
                result["executionMs"] = json!(millis(start));
                if trace
                    && let Some(id) = execution
                    && let Some(details) = hosted_trace(project, &self.client, &id).await
                {
                    result["trace"] = json!({"available":true,"nodes":details.nodes});
                    if result["status"] != "success"
                        && let Some(node) = details.failed_node
                    {
                        result["status"] = "failure".into();
                        result["error"] = json!({"node":node,"message":result["error"]});
                    }
                }
            }
            Err(error) => {
                result["error"] = (if error.is_timeout() {
                    "n8n webhook timed out"
                } else {
                    "n8n webhook request failed"
                })
                .into()
            }
        }
        if result["executionMs"].is_null() {
            result["executionMs"] = json!(millis(start));
        }
        result
    }
}

fn identifier(headers: &HeaderMap, key: &str, max: usize) -> Option<String> {
    headers
        .get(key)?
        .to_str()
        .ok()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= max
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .map(str::to_owned)
}

fn fingerprint(headers: &HeaderMap, key: &str) -> Option<String> {
    identifier(headers, key, 64)
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|value| value.to_ascii_lowercase())
}

fn shape(payload: Value, shape: ResponseShape) -> Result<Value, CliError> {
    fn acknowledgement(value: &Value) -> bool {
        value.as_object().is_some_and(|map| {
            map.is_empty()
                || map.keys().all(|key| {
                    matches!(key.as_str(), "executionId" | "workflowId" | "acknowledged")
                })
                || map
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| {
                        map.keys().all(|key| {
                            matches!(
                                key.as_str(),
                                "executionId" | "workflowId" | "message" | "status"
                            )
                        }) && matches!(
                            message.trim().to_ascii_lowercase().as_str(),
                            "workflow was started"
                                | "workflow started"
                                | "accepted"
                                | "acknowledged"
                        )
                    })
        })
    }
    let invalid = || {
        CliError::Http(
            "n8n webhook returned an acknowledgement or a response outside the declared shape"
                .into(),
        )
    };
    match (shape, payload) {
        (ResponseShape::SingleItemArray, Value::Array(mut values))
            if values.len() == 1 && values[0].is_object() && !acknowledgement(&values[0]) =>
        {
            Ok(values.remove(0))
        }
        (ResponseShape::Object, value) if value.is_object() && !acknowledgement(&value) => {
            Ok(value)
        }
        (ResponseShape::FullArray, Value::Array(values)) if !values.iter().any(acknowledgement) => {
            Ok(Value::Array(values))
        }
        _ => Err(invalid()),
    }
}

struct HostedTrace {
    nodes: Vec<String>,
    failed_node: Option<String>,
}

async fn hosted_trace(project: &Project, client: &Client, id: &str) -> Option<HostedTrace> {
    let (host, key) = project.management().ok()?;
    let mut url = endpoint(host, &["api", "v1", "executions", id]).ok()?;
    url.query_pairs_mut().append_pair("includeData", "true");
    let response = client
        .get(url)
        .header("X-N8N-API-KEY", key)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let data = bounded_json(response).await.ok()?;
    let correlated = data["id"].as_str() == Some(id)
        || data["id"]
            .as_u64()
            .is_some_and(|number| number.to_string() == id);
    if !correlated {
        return None;
    }
    let runs = data.pointer("/data/resultData/runData")?.as_object()?;
    let mut events = Vec::new();
    for (node, entries) in runs.iter().take(1024) {
        for entry in entries.as_array()?.iter().take(1024 - events.len()) {
            events.push((
                entry["executionIndex"].as_u64().unwrap_or(u64::MAX),
                node.chars().take(256).collect(),
            ));
        }
        if events.len() >= 1024 {
            break;
        }
    }
    events.sort_by_key(|event| event.0);
    let failed_node = data
        .pointer("/data/resultData/error/node/name")
        .and_then(Value::as_str)
        .map(|node| node.chars().take(256).collect());
    Some(HostedTrace {
        nodes: events.into_iter().map(|(_, node)| node).collect(),
        failed_node,
    })
}

pub(crate) fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}
