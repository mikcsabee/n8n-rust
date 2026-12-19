//! The pipeline driver: envelope → prune → validate → chat-history idiom →
//! normalize → lint → structure → lower, with the diagnostics of every phase
//! in one collector. The lowering produces the typed `FlowIr`; emission
//! (the Rust printer over it) is the only phase not here yet.

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::diagnostics::{Diagnostic, DiagnosticCollector};
use crate::emit::identifiers::IdentifierAllocator;
use crate::frontend::normalize::normalize_graph;
use crate::frontend::prune::prune;
use crate::frontend::validate::validate_graph;
use crate::ir::FlowIr;
use crate::ir::lower::Lowering;
use crate::ir::structure::analyze_structure;
use crate::lint::LintContext;
use crate::rewrite::{self, GraphRewrite};
use crate::schema::parse_workflow;

pub const NODE_ALIASES: &str = include_str!("../node-aliases.json");

pub fn aliases() -> &'static std::collections::BTreeMap<String, String> {
    static TABLE: std::sync::LazyLock<std::collections::BTreeMap<String, String>> =
        std::sync::LazyLock::new(|| {
            #[derive(serde::Deserialize)]
            struct AliasTable {
                aliases: std::collections::BTreeMap<String, String>,
            }
            serde_json::from_str::<AliasTable>(NODE_ALIASES)
                .expect("bundled aliases")
                .aliases
        });
    &TABLE
}

/// The outcome of one flow through the front end.
#[derive(Debug, Clone, Serialize)]
pub struct FlowResult {
    pub flow: String,
    pub status: &'static str,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<crate::ir::FlowMeta>,
    pub source_sha256: String,
    /// The lowered IR, when the flow compiled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir: Option<FlowIr>,
}

/// Options for [`compile_all`] and [`compile_workflow`].
#[derive(Debug, Clone, Default)]
pub struct CompileOptions {
    pub flows: Option<Vec<String>>,
    pub prompts: Option<std::path::PathBuf>,
    /// Final module directory used to resolve prompt includes. No files are written.
    pub output: Option<std::path::PathBuf>,
}

/// The result of compiling every flow in a directory.
#[derive(Debug, Serialize)]
pub struct CompileAllResult {
    pub results: Vec<FlowResult>,
    pub ok: bool,
    pub files: std::collections::BTreeMap<String, String>,
    pub contracts: std::collections::BTreeMap<String, n8n_rust_runtime::contract::InputContract>,
    pub dependencies: std::collections::BTreeMap<String, String>,
}

/// Runs the front end (envelope → prune → validate → idiom → normalize →
/// lint) over one workflow JSON document.
pub fn compile_workflow(
    json: &str,
    slug: &str,
    prompts_dir: &std::path::Path,
    config: &Config,
) -> FlowResult {
    compile_with_rewrite(json, slug, prompts_dir, config, None)
}
pub fn compile_with_rewrite(
    json: &str,
    slug: &str,
    prompts_dir: &std::path::Path,
    config: &Config,
    extension: Option<&dyn GraphRewrite>,
) -> FlowResult {
    let source_sha256 = source_hash(json);

    if config.skip.iter().any(|s| s == slug) {
        return FlowResult {
            flow: slug.to_string(),
            status: "skipped",
            diagnostics: Vec::new(),
            meta: None,
            source_sha256,
            ir: None,
        };
    }

    let mut collector = DiagnosticCollector::new();

    let mut workflow = match parse_workflow(json, slug) {
        Ok(workflow) => workflow,
        Err(error) => {
            return FlowResult {
                flow: slug.to_string(),
                status: "failed",
                diagnostics: error.diagnostics,
                meta: None,
                source_sha256,
                ir: None,
            };
        }
    };

    // Normalize only the working copy. source_sha256 covers the unmodified export.
    for node in &mut workflow.nodes {
        if let Some(legacy) = aliases().get(&node.r#type) {
            node.r#type = legacy.clone()
        }
    }
    let mut graph = match prune(&workflow, slug) {
        Ok(graph) => graph,
        Err(error) => {
            return FlowResult {
                flow: slug.to_string(),
                status: "failed",
                diagnostics: error.diagnostics,
                meta: None,
                source_sha256,
                ir: None,
            };
        }
    };

    validate_graph(&graph, slug, &mut collector);
    let history = rewrite::apply(extension, &mut graph, slug, &mut collector);

    let normalized = normalize_graph(&graph);

    LintContext::new(
        slug,
        &graph,
        normalized.clone(),
        config,
        prompts_dir,
        &mut collector,
    )
    .run();

    if !collector.errors().is_empty() {
        return FlowResult {
            flow: slug.to_string(),
            status: "failed",
            diagnostics: collector.all().to_vec(),
            meta: None,
            source_sha256,
            ir: None,
        };
    }

    // Structure analysis, then the lowering to the typed IR.
    let Some(structure) = analyze_structure(&graph, slug, &mut collector) else {
        return FlowResult {
            flow: slug.to_string(),
            status: "failed",
            diagnostics: collector.all().to_vec(),
            meta: None,
            source_sha256,
            ir: None,
        };
    };

    let input_defaults = input_defaults_of(
        normalized
            .get(&graph.inputs_node.name)
            .unwrap_or(&serde_json::Map::new()),
    );
    let mut ids = IdentifierAllocator::new();
    let lowering = Lowering::new(
        slug,
        &graph,
        &normalized,
        &structure,
        history.as_ref(),
        &mut collector,
    );
    let meta = crate::ir::FlowMeta {
        id: workflow.id.clone(),
        name: workflow.name.clone(),
    };
    let ir = lowering.lower_flow(
        &mut ids,
        &graph.inputs_node,
        input_defaults,
        meta,
        slug,
        source_sha256.clone(),
    );
    if collector.errors().is_empty() && ir.is_some() {
        FlowResult {
            flow: slug.to_string(),
            status: "compiled",
            diagnostics: collector.all().to_vec(),
            meta: Some(crate::ir::FlowMeta {
                id: workflow.id.clone(),
                name: workflow.name.clone(),
            }),
            source_sha256,
            ir,
        }
    } else {
        FlowResult {
            flow: slug.to_string(),
            status: "failed",
            diagnostics: collector.all().to_vec(),
            meta: None,
            source_sha256,
            ir: None,
        }
    }
}

/// The Inputs node's literal `jsonOutput` defaults, parsed; anything else
/// is empty (the generated code merges them under the caller's inputs).
fn input_defaults_of(params: &serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
    let Some(raw) = params.get("jsonOutput").and_then(serde_json::Value::as_str) else {
        return serde_json::Value::Object(serde_json::Map::new());
    };
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(value @ serde_json::Value::Object(_)) => value,
        _ => serde_json::Value::Object(serde_json::Map::new()),
    }
}

/// Explicit, nonrecursive discovery for projects without a catalog.
pub fn discover(dir: &std::path::Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let file = entry?.file_name();
        if let Some(name) = file.to_str().and_then(|s| s.strip_suffix(".n8n.json")) {
            names.push(name.to_owned())
        }
    }
    names.sort();
    Ok(names)
}

/// Compiles every `*.n8n.json` in `in_dir`, in slug order.
pub fn compile_all(
    in_dir: &std::path::Path,
    config: &Config,
    opts: &CompileOptions,
) -> std::io::Result<CompileAllResult> {
    let mut slugs = match &opts.flows {
        Some(selected) => selected.clone(),
        None => discover(in_dir)?,
    };
    slugs.sort();
    let mut names = std::collections::BTreeSet::new();
    for slug in &slugs {
        let module = crate::emit::identifiers::module_name(slug)?;
        if !names.insert(module) {
            return Err(std::io::Error::other(format!(
                "Ambiguous workflow slug {slug}"
            )));
        }
    }
    let prompts = opts.prompts.as_deref().unwrap_or(in_dir);
    let results = slugs
        .iter()
        .map(|slug| {
            let path = in_dir
                .join(format!("{slug}.n8n.json"))
                .canonicalize()
                .map_err(|e| {
                    std::io::Error::new(e.kind(), format!("Cannot resolve {slug}.n8n.json: {e}"))
                })?;
            if !path.starts_with(in_dir.canonicalize()?) {
                return Err(std::io::Error::other("Workflow outside project"));
            }
            let raw = std::fs::read_to_string(path)?;
            Ok(compile_workflow(&raw, slug, prompts, config))
        })
        .collect::<std::io::Result<Vec<_>>>()?;

    let ok = results.iter().all(|r| r.status != "failed");

    // Emit a complete in-memory candidate for the selected catalog.
    let version = env!("CARGO_PKG_VERSION");
    let mut files: Vec<(String, String)> = Vec::new();
    let mut contracts = std::collections::BTreeMap::new();
    let mut dependencies = std::collections::BTreeMap::new();
    if ok {
        for result in &results {
            dependencies.insert(
                format!("workflows/{}.n8n.json", result.flow),
                result.source_sha256.clone(),
            );
        }
        let mut flows: Vec<crate::emit::package::FlowMetaEntry> = Vec::new();
        let mut skipped: Vec<(String, String)> = Vec::new();
        let mut irs: Vec<&crate::ir::FlowIr> = Vec::new();
        for result in &results {
            if result.status == "skipped" {
                skipped.push((result.flow.clone(), result.source_sha256.clone()));
                continue;
            }
            let Some(ir) = &result.ir else { continue };
            irs.push(ir);
            flows.push(crate::emit::package::FlowMetaEntry {
                slug: ir.slug.clone(),
                id: ir.meta.id.clone(),
                name: ir.meta.name.clone(),
                source_sha256: ir.source_sha256.clone(),
            });
            let spec = crate::emit::flow::InputsSpec {
                allowed: config.inputs.get(&result.flow).cloned().unwrap_or_default(),
                types: config
                    .input_types
                    .get(&result.flow)
                    .cloned()
                    .unwrap_or_default(),
            };
            let contract = crate::emit::flow::input_contract(ir, &spec)?;
            for key in &ir.prompt_files {
                let root = prompts.canonicalize()?;
                let path = root.join(key).canonicalize()?;
                if !path.starts_with(&root)
                    || !path.is_file()
                    || key.contains([':', '\\'])
                    || key.split('/').any(|p| matches!(p, "" | "." | ".."))
                {
                    return Err(std::io::Error::other("Invalid prompt path"));
                }
                let hash = source_hash(&std::fs::read_to_string(path)?);
                dependencies.insert(format!("prompts/{key}"), hash);
            }
            contracts.insert(result.flow.clone(), contract);
            if opts.output.is_none() {
                continue;
            }
            let module = crate::emit::flow::emit_flow(ir, &contracts[&result.flow], version);
            files.push((
                format!("{}.rs", crate::emit::identifiers::rust_name(&ir.slug)),
                module.text,
            ));
        }
        if let Some(output) = &opts.output {
            files.push((
                "mod.rs".to_string(),
                crate::emit::package::emit_mod(&flows, &skipped),
            ));
            files.push((
                "prompts.rs".to_string(),
                crate::emit::package::emit_prompts(
                    &crate::emit::package::all_prompt_files(&irs),
                    prompts,
                    output,
                )?,
            ));
        }
    }

    let count = files.len();
    let files: std::collections::BTreeMap<_, _> = files.into_iter().collect();
    if files.len() != count {
        return Err(std::io::Error::other("Conflicting module names"));
    }
    Ok(CompileAllResult {
        results,
        ok,
        files,
        contracts,
        dependencies,
    })
}

/// sha256 of the source document, the `sourceSha256` the generated index
/// pins.
fn source_hash(json: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(json.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
