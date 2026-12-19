//! The flows compiler front end: the n8n workflow JSON goes in one end and
//! validated, pruned, normalized, linted live graphs come out the other.
//! Diagnostics are the contract — same FC codes, severities, flow/node/param
//! attribution and message text as the TypeScript compiler this ports.

pub mod compile;
pub mod config;
pub mod diagnostics;
pub mod emit;
pub mod expr;
pub mod frontend;
pub mod ir;
pub mod lint;
pub mod rewrite;
pub mod schema;

pub use compile::{CompileAllResult, CompileOptions, FlowResult, compile_all, compile_workflow};
pub use config::{Config, load_config};
pub use diagnostics::{
    Diagnostic, DiagnosticCollector, Severity, format_diagnostic, format_diagnostics,
};
pub use schema::parse_workflow;
