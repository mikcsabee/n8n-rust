//! Read-only diagnostics over the configured selection.
use crate::{error::CliError, project::Project};
use n8n_rust_compiler::{CompileOptions, Severity, compile_all};
use serde_json::{Value, json};

pub fn lint(project: &Project, strict: bool, narrow: &[String]) -> Result<Value, CliError> {
    let flows: Vec<_> = project
        .flows
        .iter()
        .filter(|f| f.compile || f.record())
        .filter(|f| narrow.is_empty() || narrow.contains(&f.slug))
        .map(|f| f.slug.clone())
        .collect();
    if narrow.iter().any(|s| !flows.contains(s)) {
        return Err(CliError::message("Unknown or disabled flow selection"));
    }
    lint_selected(
        &project.workflows,
        &project.prompts,
        &project.config,
        flows,
        strict,
    )
}

pub fn discover(dir: &std::path::Path, strict: bool, narrow: &[String]) -> Result<Value, CliError> {
    let flows = if narrow.is_empty() {
        n8n_rust_compiler::compile::discover(dir)?
    } else {
        narrow.to_vec()
    };
    if flows.is_empty() {
        return Err(CliError::message("No .n8n.json workflows found"));
    }
    lint_selected(dir, dir, &Default::default(), flows, strict)
}

fn lint_selected(
    workflows: &std::path::Path,
    prompts: &std::path::Path,
    config: &n8n_rust_compiler::Config,
    flows: Vec<String>,
    strict: bool,
) -> Result<Value, CliError> {
    let result = compile_all(
        workflows,
        config,
        &CompileOptions {
            flows: Some(flows),
            prompts: Some(prompts.to_owned()),
            output: None,
        },
    )?;
    let ok = result.ok
        && !(strict
            && result
                .results
                .iter()
                .flat_map(|r| &r.diagnostics)
                .any(|d| d.severity == Severity::Warning));
    let results: Vec<_> = result
        .results
        .iter()
        .map(|r| json!({"flow":r.flow,"status":r.status,"diagnostics":r.diagnostics}))
        .collect();
    Ok(
        json!({"ok":ok,"results":results,"stale":[],"contracts":result.contracts,"dependencies":result.dependencies}),
    )
}
