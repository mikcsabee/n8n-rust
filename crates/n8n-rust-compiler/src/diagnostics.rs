//! Every phase of the compiler — schema, prune, validate, expressions,
//! lint — reports through this one shape, and the CLI, the API and
//! flows-ui render it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "warning")]
    Warning,
    #[serde(rename = "info")]
    Info,
}

/// A single finding: "FC1xx" load/prune, "FC2xx" validate, "FC3xx"
/// expressions, "FC4xx" lint, "FC5xx" structure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    /// Flow slug, e.g. "parcel".
    pub flow: String,
    /// n8n node name, when the finding is attributable to one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Parameter path, e.g. "options.systemMessage".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    pub message: String,
}

impl Diagnostic {
    /// `error`/`warning`/`info`, the CLI's `--json` shape.
    pub fn severity_str(&self) -> &'static str {
        match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

/// Collects diagnostics through every phase of one flow's compilation.
#[derive(Debug, Default)]
pub struct DiagnosticCollector {
    items: Vec<Diagnostic>,
}

impl DiagnosticCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, diagnostic: Diagnostic) {
        self.items.push(diagnostic);
    }

    pub fn report(
        &mut self,
        severity: Severity,
        code: &str,
        flow: &str,
        message: impl Into<String>,
        node: Option<&str>,
        param: Option<&str>,
    ) {
        self.items.push(Diagnostic {
            severity,
            code: code.to_string(),
            flow: flow.to_string(),
            message: message.into(),
            node: node.map(str::to_string),
            param: param.map(str::to_string),
        });
    }

    pub fn all(&self) -> &[Diagnostic] {
        &self.items
    }

    pub fn errors(&self) -> Vec<&Diagnostic> {
        self.items
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect()
    }

    pub fn warnings(&self) -> Vec<&Diagnostic> {
        self.items
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .collect()
    }

    pub fn infos(&self) -> Vec<&Diagnostic> {
        self.items
            .iter()
            .filter(|d| d.severity == Severity::Info)
            .collect()
    }
}

/// `parcel › Format › options.systemMessage: FC401 heading '…' not found …`
pub fn format_diagnostic(d: &Diagnostic) -> String {
    let location = [Some(d.flow.as_str()), d.node.as_deref(), d.param.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" › ");
    format!("{}: {} {}", location, d.code, d.message)
}

pub fn format_diagnostics(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(format_diagnostic)
        .collect::<Vec<_>>()
        .join("\n")
}
