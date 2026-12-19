//! Envelope schema for `*.n8n.json` workflows. Covers only what pruning
//! needs; unknown node keys pass through.

use serde::Deserialize;
use serde_json::Value;

use crate::diagnostics::{Diagnostic, Severity};

/// One n8n node. Unknown keys pass through, like the TypeScript schema's
/// `.passthrough()`; `parameters` keeps every shape the registry validates.
#[derive(Debug, Clone, Deserialize)]
pub struct WorkflowNode {
    pub id: Option<String>,
    pub name: String,
    pub r#type: String,
    #[serde(rename = "typeVersion")]
    pub type_version: f64,
    #[serde(default)]
    pub parameters: serde_json::Map<String, Value>,
    pub credentials: Option<Value>,
    pub disabled: Option<bool>,
    #[serde(rename = "onError")]
    pub on_error: Option<String>,
    #[serde(rename = "retryOnFail")]
    pub retry_on_fail: Option<bool>,
    #[serde(rename = "alwaysOutputData")]
    pub always_output_data: Option<bool>,
    #[serde(rename = "executeOnce")]
    pub execute_once: Option<bool>,
}

impl WorkflowNode {
    /// The `type@version` registry key, formatted the way the TypeScript
    /// compiler's template literal does (integral versions print without a
    /// decimal point, exactly like JS number-to-string).
    pub fn registry_key(&self) -> String {
        format!(
            "{}@{}",
            self.r#type,
            crate::frontend::registry::js_number_string(self.type_version)
        )
    }
}

/// `connections[from][connType][outputIndex][targetIndex]` — n8n's
/// `NodeInputConnections` shape. Kept as raw JSON: only the connection
/// walk reads it, and it tolerates nulls in the target arrays.
pub type Connections = serde_json::Map<String, Value>;

#[derive(Debug, Clone, Deserialize)]
pub struct WorkflowSettings {
    #[serde(rename = "executionOrder")]
    pub execution_order: Option<String>,
}

/// The workflow envelope.
#[derive(Debug, Clone, Deserialize)]
pub struct Workflow {
    pub name: Option<String>,
    pub id: Option<String>,
    pub nodes: Vec<WorkflowNode>,
    #[serde(default = "serde_json::Map::new")]
    pub connections: Connections,
    pub settings: Option<WorkflowSettings>,
    #[serde(default, rename = "pinData")]
    pub pin_data: Option<serde_json::Map<String, Value>>,
}

/// The failure payload of [`parse_workflow`]: the human message plus the
/// FC10x diagnostics that name what is wrong.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct WorkflowParseError {
    pub message: String,
    pub diagnostics: Vec<Diagnostic>,
}

impl WorkflowParseError {
    fn new(message: String, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            message,
            diagnostics,
        }
    }
}

/// Parses and validates a workflow JSON document. FC101 (bad JSON or a
/// shape violation), FC102 (`executionOrder != "v1"`), FC103 (pinData
/// present) come back as the error's diagnostics.
pub fn parse_workflow(raw: &str, flow: &str) -> Result<Workflow, WorkflowParseError> {
    let parsed: Value = serde_json::from_str(raw).map_err(|error| {
        WorkflowParseError::new(
            format!("Invalid JSON for flow '{flow}'"),
            vec![Diagnostic {
                severity: Severity::Error,
                code: "FC101".to_string(),
                flow: flow.to_string(),
                node: None,
                param: None,
                message: format!("invalid JSON: {error}"),
            }],
        )
    })?;

    let workflow: Workflow = serde_json::from_value(parsed.clone()).map_err(|error| {
        WorkflowParseError::new(
            format!("Schema validation failed for flow '{flow}'"),
            vec![Diagnostic {
                severity: Severity::Error,
                code: "FC101".to_string(),
                flow: flow.to_string(),
                node: None,
                param: None,
                message: format!("workflow does not match the expected shape: {error}"),
            }],
        )
    })?;

    let mut diagnostics = Vec::new();
    if workflow
        .settings
        .as_ref()
        .and_then(|s| s.execution_order.as_deref())
        != Some("v1")
    {
        let order = workflow
            .settings
            .as_ref()
            .and_then(|s| s.execution_order.clone());
        let shown = match order {
            Some(o) => format!("\"{o}\""),
            // JSON.stringify(undefined) is undefined, printed bare.
            None => "undefined".to_string(),
        };
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            code: "FC102".to_string(),
            flow: flow.to_string(),
            node: None,
            param: None,
            message: format!("settings.executionOrder is {shown}, expected \"v1\""),
        });
    }
    if let Some(pin_data) = &workflow.pin_data
        && !pin_data.is_empty()
    {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            code: "FC103".to_string(),
            flow: flow.to_string(),
            node: None,
            param: None,
            message: format!(
                "pinData is present with {} pinned node(s); pinned data is not supported",
                pin_data.len()
            ),
        });
    }
    if !diagnostics.is_empty() {
        return Err(WorkflowParseError::new(
            format!("Envelope checks failed for flow '{flow}'"),
            diagnostics,
        ));
    }
    Ok(workflow)
}
