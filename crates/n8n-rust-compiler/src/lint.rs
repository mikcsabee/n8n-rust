//! Lint rules FC401–FC408.
//!
//! Nothing is linted on ignored nodes, and skipped flows are not linted at
//! all. All rules run over the **live** graph and the md files referenced by
//! live `mdprompt load` nodes — parsed with the same
//! `n8n_rust_runtime::prompts` parser the runtime uses, so the compiler and the
//! run see one truth.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::Value;

use crate::config::Config;
use crate::diagnostics::{DiagnosticCollector, Severity};
use crate::expr::analyze::analyze_code;
use crate::expr::split::{Chunk, expression_str, split_parameter_value};
use crate::frontend::normalize::Parameters;
use crate::frontend::prune::LiveGraph;

/// What the lint needs at hand: the graph, its normalized parameters, the
/// consumer config, the prompts dir and the collector to report through.
pub struct LintContext<'a> {
    pub flow: String,
    pub graph: &'a LiveGraph,
    normalized: Parameters,
    pub config: &'a Config,
    /// Prompts dir, used to resolve literal `filePath` values.
    pub prompts_dir: PathBuf,
    /// Loaded md files by resolved path.
    prompts_cache: BTreeMap<PathBuf, n8n_rust_runtime::prompts::PromptFile>,
    /// md file each live `mdprompt load` node loads, by node name.
    md_files_by_node: BTreeMap<String, PathBuf>,
    collector: &'a mut DiagnosticCollector,
}

/// A `$('X').item.json['Heading']` (or `.json.Heading`) read found in a
/// parameter.
struct HeadingRead {
    source_node: String,
    /// The heading key (None when the path isn't static).
    heading: Option<String>,
    /// Parameter path of the read (e.g. `options.systemMessage`).
    path: Option<String>,
}

impl<'a> LintContext<'a> {
    pub fn new(
        flow: &str,
        graph: &'a LiveGraph,
        normalized: Parameters,
        config: &'a Config,
        prompts_dir: impl Into<PathBuf>,
        collector: &'a mut DiagnosticCollector,
    ) -> Self {
        Self {
            flow: flow.to_string(),
            graph,
            normalized,
            config,
            prompts_dir: prompts_dir.into(),
            prompts_cache: BTreeMap::new(),
            md_files_by_node: BTreeMap::new(),
            collector,
        }
    }

    fn params_of(&self, node: &str) -> serde_json::Map<String, Value> {
        self.normalized.get(node).cloned().unwrap_or_default()
    }

    fn report(
        &mut self,
        severity: Severity,
        code: &str,
        message: String,
        node: Option<&str>,
        param: Option<&str>,
    ) {
        self.collector
            .report(severity, code, &self.flow, message, node, param);
    }

    pub fn run(mut self) {
        self.resolve_md_files();
        self.lint_heading_reads(); // FC401
        self.lint_prompt_variables(); // FC402 / FC403
        self.lint_inputs_field_reads(); // FC404
        self.lint_inputs_model_defaults(); // FC405
        self.lint_unclosed_expressions(); // FC406
        self.lint_inputs_expression(); // FC407
        self.lint_unused_headings(); // FC408
    }
}

impl LintContext<'_> {
    /// Resolves the md file each live `mdprompt load` node loads: a literal
    /// `filePath`, or a `filePath` expression reading
    /// `$('Values'|'Inputs').item.json.prompts`, resolved through the
    /// Inputs defaults (FC407 flows have no static defaults → no file).
    fn resolve_md_files(&mut self) {
        for node in self.graph.live.values() {
            if node.r#type != "n8n-nodes-base.mdprompt" {
                continue;
            }
            let params = self.params_of(&node.name);
            if params.get("mode").and_then(Value::as_str).unwrap_or("load") != "load" {
                continue;
            }
            let file = match params.get("filePath") {
                Some(Value::String(path)) if !path.starts_with('=') => Some(path.clone()),
                Some(Value::String(_)) => {
                    // An expression: resolve through the Inputs defaults.
                    let reads = self.find_inputs_json_reads(&Value::Object(params.clone()));
                    reads
                        .into_iter()
                        .find(|r| r.field == "prompts")
                        .and_then(|r| r.static_value)
                        .and_then(|v| v.as_str().map(str::to_string))
                }
                _ => None,
            };
            let Some(file) = file else { continue };
            let resolved = self.prompts_dir.join(&file);
            if !self.prompts_cache.contains_key(&resolved) {
                use n8n_rust_runtime::prompts::{FsPrompts, PromptStore};
                let parsed = match FsPrompts::new(&self.prompts_dir).file(&file) {
                    Ok(parsed) => (*parsed).clone(),
                    Err(error) => {
                        self.collector.report(
                            Severity::Error,
                            "FC205",
                            &self.flow,
                            error.to_string(),
                            Some(&node.name),
                            Some("filePath"),
                        );
                        continue;
                    }
                };
                self.prompts_cache.insert(resolved.clone(), parsed);
            }
            self.md_files_by_node.insert(node.name.clone(), resolved);
        }
    }

    /// Finds `$('X').item.json['Heading']` (and `.json.Heading`) reads in a
    /// value.
    fn find_heading_reads(&self, value: &Value, out: &mut Vec<HeadingRead>, path: &str) {
        match value {
            Value::String(_) if expression_str(value).is_some() => {
                let Some(chunks) = split_parameter_value(value) else {
                    return;
                };
                for chunk in chunks {
                    if !chunk.is_code() {
                        continue;
                    }
                    for r#ref in analyze_code(chunk.text()).refs {
                        out.push(HeadingRead {
                            source_node: r#ref.name.clone(),
                            heading: r#ref.json_path.clone(),
                            path: if path.is_empty() {
                                None
                            } else {
                                Some(path.to_string())
                            },
                        });
                    }
                }
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    self.find_heading_reads(item, out, &format!("{path}[{i}]"));
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    let child = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    self.find_heading_reads(v, out, &child);
                }
            }
            _ => {}
        }
    }

    /// Records FC401 for heading reads whose source md file lacks the heading.
    fn lint_heading_reads(&mut self) {
        for node in self.graph.live.values() {
            let mut reads = Vec::new();
            let params = self.params_of(&node.name);
            self.find_heading_reads(&Value::Object(params), &mut reads, "");
            for read in reads {
                let Some(md_file) = self.md_files_by_node.get(&read.source_node) else {
                    continue; // source isn't a live mdprompt load node
                };
                let Some(heading) = read.heading.as_deref() else {
                    continue;
                };
                let Some(prompts) = self.prompts_cache.get(md_file) else {
                    continue;
                };
                if prompts.text(heading).is_err() && prompts.json(heading).is_err() {
                    self.report(
                        Severity::Warning,
                        "FC401",
                        format!(
                            "heading '{heading}' not found in {}",
                            md_file
                                .file_name()
                                .map(|f| f.to_string_lossy())
                                .unwrap_or_default()
                        ),
                        Some(&node.name),
                        read.path.as_deref(),
                    );
                }
            }
        }
    }

    /// The text of a section: string sections as-is, json sections
    /// re-serialized (the TS lint stringifies the parsed value for
    /// `$var` scanning).
    fn section_text(
        prompts: &n8n_rust_runtime::prompts::PromptFile,
        heading: &str,
    ) -> Option<String> {
        if let Ok(text) = prompts.text(heading) {
            return Some(text.to_string());
        }
        prompts
            .json(heading)
            .ok()
            .map(|value| serde_json::to_string(value).expect("plain JSON serializes"))
    }

    /// Resolves the text a `compile` node compiles: a literal, a heading
    /// read from a load node's result (`$('LoadTemplate').item.json['H']`),
    /// or a `$json['Heading']` read (resolved through the node's main
    /// predecessors).
    fn resolve_compiled_prompt_text(&self, node_name: &str, prompt: &Value) -> Option<String> {
        let Value::String(prompt) = prompt else {
            return None;
        };
        if !prompt.starts_with('=') {
            return Some(prompt.clone());
        }
        let chunks = split_parameter_value(&Value::String(prompt.clone()))?;
        for chunk in chunks {
            if !chunk.is_code() {
                continue;
            }
            for r#ref in analyze_code(chunk.text()).refs {
                let Some(md_file) = self.md_files_by_node.get(&r#ref.name) else {
                    continue;
                };
                let prompts = self.prompts_cache.get(md_file)?;
                if let Some(heading) = &r#ref.json_path
                    && let Some(text) = Self::section_text(prompts, heading)
                {
                    return Some(text);
                }
            }
            let json_heading = json_heading_of(chunk.text());
            if let Some(heading) = json_heading {
                let md_file = self.md_file_upstream(node_name)?;
                let prompts = self.prompts_cache.get(&md_file)?;
                if let Some(text) = Self::section_text(prompts, &heading) {
                    return Some(text);
                }
            }
        }
        None
    }

    /// Walks back from `node` along single-main-predecessor chains through
    /// pass-through nodes (If/Merge), returning the md file of the first
    /// `mdprompt load` node reached — the file a `$json['Heading']` read in
    /// `node` resolves against.
    fn md_file_upstream(&self, node_name: &str) -> Option<PathBuf> {
        let mut current = node_name.to_string();
        for _ in 0..=self.graph.live.len() {
            let pred = self.main_predecessor(&current)?;
            if let Some(md_file) = self.md_files_by_node.get(&pred) {
                return Some(md_file.clone());
            }
            let pred_node = self.graph.live.get(&pred)?;
            if !matches!(
                pred_node.r#type.as_str(),
                "n8n-nodes-base.if" | "n8n-nodes-base.merge"
            ) {
                return None;
            }
            current = pred;
        }
        None
    }

    fn main_predecessor(&self, node_name: &str) -> Option<String> {
        let preds: Vec<&str> = self
            .graph
            .edges
            .iter()
            .filter(|e| e.to == node_name)
            .map(|e| e.from.as_str())
            .collect();
        (preds.len() == 1).then(|| preds[0].to_string())
    }

    /// Finds `$('Inputs'|'Values').item.json.X` reads in a value, resolving
    /// the static value through the Inputs defaults when X is statically
    /// known. The lint field is the **root** path segment: for
    /// `.json.items.length` it is `items`, because that
    /// is the key the Inputs default or the flow input schema must provide.
    fn find_inputs_json_reads(&self, value: &Value) -> Vec<InputsRead> {
        let mut out = Vec::new();
        let inputs_defaults = self.inputs_defaults();
        Self::walk_inputs_reads(value, &inputs_defaults, &mut out);
        out
    }

    fn walk_inputs_reads(
        value: &Value,
        inputs_defaults: &Option<serde_json::Map<String, Value>>,
        out: &mut Vec<InputsRead>,
    ) {
        match value {
            Value::String(_) if expression_str(value).is_some() => {
                let Some(chunks) = split_parameter_value(value) else {
                    return;
                };
                for chunk in chunks {
                    if !chunk.is_code() {
                        continue;
                    }
                    for r#ref in analyze_code(chunk.text()).refs {
                        if matches!(r#ref.name.as_str(), "Inputs" | "Values")
                            && let Some(path) = &r#ref.json_path
                        {
                            let field = path.split('.').next().unwrap_or_default().to_string();
                            let static_value = inputs_defaults
                                .as_ref()
                                .and_then(|d| d.get(&field).cloned());
                            out.push(InputsRead {
                                field,
                                static_value,
                            });
                        }
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    Self::walk_inputs_reads(item, inputs_defaults, out);
                }
            }
            Value::Object(map) => {
                for v in map.values() {
                    Self::walk_inputs_reads(v, inputs_defaults, out);
                }
            }
            _ => {}
        }
    }

    /// Parses the Inputs node's `jsonOutput` default; None when it's an
    /// expression (FC407).
    fn inputs_defaults(&self) -> Option<serde_json::Map<String, Value>> {
        let json_output = self.graph.inputs_node.parameters.get("jsonOutput")?;
        let Value::String(text) = json_output else {
            return None;
        };
        if text.starts_with('=') {
            return None;
        }
        serde_json::from_str(text).ok()
    }

    fn lint_prompt_variables(&mut self) {
        for node in self.graph.live.values() {
            if node.r#type != "n8n-nodes-base.mdprompt" {
                continue;
            }
            let params = self.params_of(&node.name);
            if params.get("mode").and_then(Value::as_str).unwrap_or("load") != "compile" {
                continue;
            }
            let Some(prompt_text) = self.resolve_compiled_prompt_text(
                &node.name,
                params.get("prompt").unwrap_or(&Value::Null),
            ) else {
                continue;
            };

            let supplied: Vec<String> = params
                .get("variables")
                .and_then(Value::as_object)
                .and_then(|v| v.get("array"))
                .and_then(Value::as_array)
                .map(|array| {
                    array
                        .iter()
                        .filter_map(|v| v.get("key").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();

            // Every $name in the prompt text, deduplicated for membership
            // checks (the TS lint scans with a regex and a Set).
            let used: BTreeSet<String> = prompt_text
                .match_indices('$')
                .filter_map(|(i, _)| {
                    let rest = &prompt_text[i + 1..];
                    let name: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    (!name.is_empty()).then_some(name)
                })
                .collect();

            for var_name in &used {
                if !supplied.contains(var_name) {
                    self.report(
                        Severity::Warning,
                        "FC402",
                        format!("variable '{var_name}' is used by the prompt but no variable supplies it"),
                        Some(&node.name),
                        Some("prompt"),
                    );
                }
            }
            for var_name in &supplied {
                if !used.contains(var_name) {
                    self.report(
                        Severity::Warning,
                        "FC403",
                        format!("variable '{var_name}' is supplied but never used by the prompt"),
                        Some(&node.name),
                        Some("prompt"),
                    );
                }
            }
        }
    }

    fn lint_inputs_field_reads(&mut self) {
        let inputs_defaults = self.inputs_defaults();
        let allowed: BTreeSet<String> = self
            .config
            .inputs
            .get(&self.flow)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect();
        for node in self.graph.live.values() {
            if node.name == "Inputs" || node.name == "Values" {
                continue;
            }
            let params = self.params_of(&node.name);
            let reads = self.find_inputs_json_reads(&Value::Object(params));
            for read in reads {
                if read.field.is_empty() {
                    continue;
                }
                let in_defaults = inputs_defaults
                    .as_ref()
                    .is_some_and(|d| d.contains_key(&read.field));
                if !in_defaults && !allowed.contains(&read.field) {
                    self.report(
                        Severity::Warning,
                        "FC404",
                        format!(
                            "field '{}' is read from the Inputs node but is neither in the Inputs defaults nor in inputs['{}']",
                            read.field, self.flow
                        ),
                        Some(&node.name),
                        None,
                    );
                }
            }
        }
    }

    fn lint_inputs_model_defaults(&mut self) {
        let Some(inputs_defaults) = self.inputs_defaults() else {
            return;
        };
        let check = |ctx: &mut Self, field: &str, list: Option<&Vec<String>>, list_name: &str| {
            let Some(list) = list else { return }; // rule skipped when the list is absent
            let Some(value) = inputs_defaults.get(field) else {
                return;
            };
            if let Some(model) = value.as_str()
                && !list.contains(&model.to_string())
            {
                ctx.report(
                    Severity::Warning,
                    "FC405",
                    format!("Inputs default '{field}' value '{model}' is not in {list_name}"),
                    Some("Inputs"),
                    Some(&format!("jsonOutput.{field}")),
                );
            }
        };
        check(
            self,
            "model",
            self.config.known_models.as_ref(),
            "knownModels",
        );
        check(
            self,
            "imageModel",
            self.config.known_image_models.as_ref(),
            "knownImageModels",
        );
    }

    fn lint_unclosed_expressions(&mut self) {
        for node in self.graph.live.values() {
            self.walk_unclosed(&node.name, &Value::Object(node.parameters.clone()), "");
        }
    }

    fn walk_unclosed(&mut self, node: &str, value: &Value, path: &str) {
        match value {
            Value::String(_) if expression_str(value).is_some() => {
                let Some(chunks) = split_parameter_value(value) else {
                    return;
                };
                let last_code = chunks.iter().rev().find(|c| c.is_code());
                if let Some(Chunk::Code {
                    has_closing_brackets: false,
                    ..
                }) = last_code
                {
                    self.report(
                        Severity::Warning,
                        "FC406",
                        "expression has an unclosed '{{' and throws at runtime".to_string(),
                        Some(node),
                        if path.is_empty() { None } else { Some(path) },
                    );
                }
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    self.walk_unclosed(node, item, &format!("{path}[{i}]"));
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    let child = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    self.walk_unclosed(node, v, &child);
                }
            }
            _ => {}
        }
    }

    fn lint_inputs_expression(&mut self) {
        let Some(Value::String(json_output)) = self.graph.inputs_node.parameters.get("jsonOutput")
        else {
            return;
        };
        if json_output.starts_with('=') {
            self.report(
                Severity::Info,
                "FC407",
                "Inputs.jsonOutput is an expression, so the flow has no static defaults"
                    .to_string(),
                Some("Inputs"),
                Some("jsonOutput"),
            );
        }
    }

    fn lint_unused_headings(&mut self) {
        // All headings read from each md file, across the whole flow.
        let mut read_headings: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
        for node in self.graph.live.values() {
            let mut reads = Vec::new();
            let params = self.params_of(&node.name);
            self.find_heading_reads(&Value::Object(params), &mut reads, "");
            for read in reads {
                let Some(md_file) = self.md_files_by_node.get(&read.source_node) else {
                    continue;
                };
                if let Some(heading) = read.heading {
                    read_headings
                        .entry(md_file.clone())
                        .or_default()
                        .insert(heading);
                }
            }
            // $json['Heading'] reads inside compile nodes resolve against
            // the md file upstream of the node.
            if node.r#type == "n8n-nodes-base.mdprompt" {
                let params = self.params_of(&node.name);
                if let Some(Value::String(prompt)) = params.get("prompt")
                    && prompt.starts_with('=')
                    && let Some(heading) = self.prompt_json_heading(prompt)
                    && let Some(md_file) = self.md_file_upstream(&node.name)
                {
                    read_headings.entry(md_file).or_default().insert(heading);
                }
            }
        }

        for (md_file, headings) in read_headings {
            let Some(prompts) = self.prompts_cache.get(&md_file) else {
                continue;
            };
            let unused: Vec<String> = prompts
                .headings()
                .filter(|h| !headings.contains(*h))
                .map(str::to_string)
                .collect();
            for heading in unused {
                if !headings.contains(heading.as_str()) {
                    self.report(
                        Severity::Info,
                        "FC408",
                        format!(
                            "heading '{heading}' in {} is not read by any node",
                            md_file
                                .file_name()
                                .map(|f| f.to_string_lossy())
                                .unwrap_or_default()
                        ),
                        None,
                        None,
                    );
                }
            }
        }
    }

    /// `$json['Heading']` / `$json.Heading` read inside a compile prompt
    /// expression.
    fn prompt_json_heading(&self, expr: &str) -> Option<String> {
        let chunks = split_parameter_value(&Value::String(expr.to_string()))?;
        for chunk in chunks {
            if !chunk.is_code() {
                continue;
            }
            if let Some(heading) = json_heading_of(chunk.text()) {
                return Some(heading);
            }
        }
        None
    }
}

struct InputsRead {
    field: String,
    static_value: Option<Value>,
}

/// `$json['Heading']` / `$json.Heading` read in a code chunk.
fn json_heading_of(code: &str) -> Option<String> {
    let code = code.trim();
    if let Some(rest) = code.strip_prefix("$json['")
        && let Some(heading) = rest.strip_suffix("']")
    {
        return Some(heading.to_string());
    }
    if let Some(rest) = code.strip_prefix("$json.")
        && !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Some(rest.to_string());
    }
    None
}
