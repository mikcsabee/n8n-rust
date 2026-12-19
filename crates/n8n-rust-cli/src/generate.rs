//! Plan Rust modules and n8n fixtures together, then publish as one generation.
use crate::{
    cases,
    error::CliError,
    project::Project,
    publication::{self, Files, Manifest, Writer, digest},
    recorder,
};
use n8n_rust_compiler::{
    CompileAllResult, CompileOptions, Severity, compile_all,
    ir::{Block, NodeOp, Stmt},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

type Result<T> = std::result::Result<T, CliError>;

pub(crate) struct Scratch(pub(crate) PathBuf);
impl Scratch {
    pub(crate) fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "n8n-rust-generation-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path.canonicalize()?)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn selected(project: &Project) -> Result<Vec<String>> {
    let mut flows = Vec::new();
    for flow in &project.flows {
        let source =
            project.checked_path(&project.workflows.join(format!("{}.n8n.json", flow.slug)))?;
        if flow.compile || flow.record() || source.is_file() {
            flows.push(flow.slug.clone());
        }
    }
    Ok(flows)
}

fn report(result: &CompileAllResult, strict: bool) -> Value {
    let diagnostics: Vec<_> = result
        .results
        .iter()
        .flat_map(|flow| &flow.diagnostics)
        .collect();
    let results: Vec<_> = result
        .results
        .iter()
        .map(|flow| {
            json!({
                "flow":flow.flow,"status":flow.status,"diagnostics":flow.diagnostics
            })
        })
        .collect();
    json!({
        "ok":result.ok && !(strict && diagnostics.iter().any(|d|d.severity == Severity::Warning)),
        "results":results,"diagnostics":diagnostics,"stale":[],"changedPaths":[],"caseCount":0
    })
}

pub fn compile(
    project: &Project,
    check: bool,
    strict: bool,
    recorder_path: Option<&Path>,
) -> Result<Value> {
    if !check
        && publication::read(project, &Writer::directory(project).join("pending.json"))?.is_some()
    {
        // Restore the last successful file set before analysing files from an interrupted sync.
        drop(Writer::lock(project)?);
    }
    let flows = selected(project)?;
    let options = CompileOptions {
        flows: Some(flows.clone()),
        prompts: Some(project.prompts.clone()),
        output: None,
    };
    let mut initial = compile_all(&project.workflows, &project.config, &options)?;
    let mut report = report(&initial, strict);
    if report["ok"] == false {
        return Ok(report);
    }
    let record_only: Vec<_> = project
        .flows
        .iter()
        .filter(|flow| flow.record() && !flow.compile)
        .map(|flow| flow.slug.clone())
        .collect();
    if !record_only.is_empty() {
        let mut config = project.config.clone();
        config.skip.retain(|slug| !record_only.contains(slug));
        let reference = compile_all(
            &project.workflows,
            &config,
            &CompileOptions {
                flows: Some(record_only),
                ..options
            },
        )?;
        let reference_report = self::report(&reference, strict);
        if reference_report["ok"] == false {
            return Ok(reference_report);
        }
        initial.dependencies.extend(reference.dependencies);
    }
    if let Err(failure) = generate(project, &flows, &initial, check, recorder_path, &mut report) {
        report["ok"] = false.into();
        report["error"] = failure.to_string().into();
    }
    Ok(report)
}

fn generate(
    project: &Project,
    flows: &[String],
    initial: &CompileAllResult,
    check: bool,
    recorder_path: Option<&Path>,
    report: &mut Value,
) -> Result<()> {
    let _reader = if check {
        Writer::read_lock(project)?
    } else {
        None
    };
    let writer = if check {
        if publication::read(project, &Writer::directory(project).join("pending.json"))?.is_some() {
            return Err(CliError::message(
                "Previous publication was interrupted. Run compile to recover.",
            ));
        }
        None
    } else {
        Some(Writer::lock(project)?)
    };
    let old = publication::existing(project)?;
    let scratch = Scratch::new()?;
    let snapshot = capture(project, flows, initial)?;
    if initial.dependencies.iter().any(|(name, hash)| {
        snapshot
            .get(name)
            .is_none_or(|bytes| digest(bytes) != *hash)
    }) {
        return Err(CliError::message(
            "Inputs changed during compiler preflight",
        ));
    }
    let reloaded = Project::load(Some(project.source.clone()))?;
    if reloaded.describe() != project.describe()
        || serde_json::to_vec(&reloaded.config)? != serde_json::to_vec(&project.config)?
    {
        return Err(CliError::message(
            "Project catalog changed during compiler preflight",
        ));
    }
    let mut staged = project.clone();
    staged.root = scratch.0.clone();
    staged.workflows = staged.root.join("workflows");
    staged.prompts = staged.root.join("prompts");
    staged.labs = staged.root.join("labs");
    staged.cases = staged.root.join("cases");
    for dir in [
        &staged.workflows,
        &staged.prompts,
        &staged.labs,
        &staged.cases,
    ] {
        fs::create_dir(dir)?;
    }
    for (name, bytes) in &snapshot {
        if name == "project.toml" || name == "compiler.json" {
            continue;
        }
        let path = staged.root.join(name);
        fs::create_dir_all(path.parent().expect("staging parent"))?;
        fs::write(path, bytes)?;
    }

    let options = CompileOptions {
        flows: Some(flows.to_vec()),
        prompts: Some(staged.prompts.clone()),
        output: Some(staged.root.join("generated")),
    };
    let result = compile_all(&staged.workflows, &staged.config, &options)?;
    if !result.ok
        || result
            .dependencies
            .iter()
            .any(|(key, value)| initial.dependencies.get(key) != Some(value))
        || result
            .results
            .iter()
            .map(|flow| &flow.diagnostics)
            .ne(initial.results.iter().map(|flow| &flow.diagnostics))
    {
        return Err(CliError::message(
            "Inputs changed during compiler preflight",
        ));
    }

    let mut manifest = Manifest {
        schema: 1,
        ..Manifest::default()
    };
    manifest.inputs.extend(
        snapshot
            .iter()
            .filter(|(key, _)| key.as_str() != "project.toml" && key.as_str() != "compiler.json")
            .map(|(key, value)| (key.clone(), digest(value))),
    );
    manifest
        .inputs
        .insert("compiler".into(), env!("N8N_RUST_GENERATOR_ID").into());
    manifest.inputs.insert(
        "selection".into(),
        digest(&serde_json::to_vec(
            &project
                .flows
                .iter()
                .map(|flow| (&flow.slug, flow.compile, flow.record(), flow.lab))
                .collect::<Vec<_>>(),
        )?),
    );
    manifest.inputs.insert(
        "compiler-options".into(),
        digest(&serde_json::to_vec(&project.config)?),
    );
    manifest.inputs.insert(
        "aliases".into(),
        digest(n8n_rust_compiler::compile::NODE_ALIASES.as_bytes()),
    );

    let contracts = json_file(&result.contracts)?;
    let mut files: Files = result
        .files
        .into_iter()
        .map(|(name, text)| (name, text.into_bytes()))
        .collect();
    files.insert("contracts.json".into(), contracts);
    let prompt_keys = result
        .dependencies
        .keys()
        .filter_map(|name| name.strip_prefix("prompts/").map(str::to_owned))
        .collect();
    files.insert(
        "prompts.rs".into(),
        n8n_rust_compiler::emit::package::emit_prompts(
            &prompt_keys,
            &project.prompts,
            &project.output,
        )?
        .into_bytes(),
    );

    let mut jobs = Vec::new();
    let mut catalog: Vec<_> = staged.flows.iter().filter(|flow| flow.record()).collect();
    catalog.sort_by_key(|flow| &flow.slug);
    for flow in catalog {
        let Some(contract) = result.contracts.get(&flow.slug) else {
            // A skipped flow can still record if the pinned reference and input contract support it.
            let mut config = staged.config.clone();
            config.skip.retain(|slug| slug != &flow.slug);
            let analysis = compile_all(
                &staged.workflows,
                &config,
                &CompileOptions {
                    flows: Some(vec![flow.slug.clone()]),
                    prompts: Some(staged.prompts.clone()),
                    output: None,
                },
            )?;
            let contract = analysis.contracts.get(&flow.slug).ok_or_else(|| {
                CliError::message(format!(
                    "Cannot derive reference contract for {}",
                    flow.slug
                ))
            })?;
            let local = self_contained(&analysis, &flow.slug);
            jobs.push((
                flow.slug.clone(),
                contract.clone(),
                cases::prepare(&staged, flow, contract, local)?,
            ));
            continue;
        };
        let local = result
            .results
            .iter()
            .find(|r| r.flow == flow.slug)
            .and_then(|r| r.ir.as_ref())
            .is_some_and(|ir| {
                independent(&ir.entry) && ir.joins.iter().all(|join| independent(&join.block))
            });
        jobs.push((
            flow.slug.clone(),
            contract.clone(),
            cases::prepare(&staged, flow, contract, local)?,
        ));
    }

    let entry = if jobs.is_empty() {
        None
    } else {
        Some(find_recorder(recorder_path)?)
    };
    let tools = entry
        .as_deref()
        .map(tool_inputs)
        .transpose()?
        .unwrap_or_default();
    for (name, bytes) in &tools {
        manifest
            .inputs
            .insert(format!("tools/{name}"), digest(bytes));
    }
    let mut count = 0;
    for (slug, contract, prepared) in jobs {
        for case in prepared {
            count += 1;
            let key = format!("{slug}/{}", case.id);
            let source_key = format!("workflows/{slug}.n8n.json");
            let hash = &manifest.inputs[&source_key];
            let scenario_path = format!("conformance/scenarios/{key}.scenario.json");
            let recording_path = format!("conformance/recordings/{key}.recording.json");
            let scenario = json_file(&case.scenario)?;
            let identity: BTreeMap<_, _> = manifest
                .inputs
                .iter()
                .filter(|(name, _)| {
                    name.starts_with("tools/")
                        || matches!(name.as_str(), "compiler" | "compiler-options" | "aliases")
                })
                .collect();
            let prompt_hashes: BTreeMap<_, _> = manifest
                .inputs
                .iter()
                .filter(|(name, _)| name.starts_with("prompts/"))
                .collect();
            let fingerprint = digest(&serde_json::to_vec(&json!([
                identity,
                hash,
                prompt_hashes,
                slug,
                case,
                contract
            ]))?);
            let cached = if !check && old.pairs.get(&key) == Some(&fingerprint) {
                match (
                    cached(project, &old, &scenario_path)?,
                    cached(project, &old, &recording_path)?,
                ) {
                    (Some(previous), Some(recording)) if previous == scenario => Some(recording),
                    _ => None,
                }
            } else {
                None
            };
            let recording = if let Some(recording) = cached {
                recording
            } else {
                recorder::record(
                    entry.as_deref().expect("recorder required for cases"),
                    &staged.root.join(&source_key),
                    &staged.prompts,
                    &case,
                    &contract,
                    hash,
                )
                .map_err(|error| CliError::message(format!("{key}: {error}")))?
            };
            files.insert(scenario_path, scenario);
            files.insert(recording_path, recording);
            manifest.pairs.insert(key, fingerprint);
        }
    }
    report["caseCount"] = count.into();
    if capture(project, flows, initial)? != snapshot
        || entry
            .as_deref()
            .map(tool_inputs)
            .transpose()?
            .unwrap_or_default()
            != tools
    {
        return Err(CliError::message(
            "Inputs changed while recording. Run compile again.",
        ));
    }
    manifest.files = files
        .iter()
        .map(|(name, bytes)| (name.clone(), digest(bytes)))
        .collect();
    files.insert(publication::MANIFEST.into(), json_file(&manifest)?);
    let changed = publication::differences(project, &old, &files)?;
    report["changedPaths"] = json!(changed);
    let mut expectations = Vec::new();
    for name in &changed {
        if !name.starts_with("conformance/recordings/") || !old.files.contains_key(name) {
            continue;
        }
        let previous = publication::read(project, &project.output.join(name))?;
        let read_result = |bytes: Option<&Vec<u8>>| {
            bytes
                .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
                .and_then(|value| value.get("result").cloned())
        };
        let before = read_result(previous.as_ref());
        let after = read_result(files.get(name));
        if before != after {
            expectations.push(json!({"path":name,"before":before,"after":after}));
        }
    }
    report["recordingChanges"] = json!(expectations);
    if let Some(writer) = writer {
        if selected(project)? != flows || capture(project, flows, initial)? != snapshot {
            return Err(CliError::message(
                "Inputs changed before publication. Run compile again.",
            ));
        }
        writer.publish(&files, &changed, &old)?;
    } else {
        report["stale"] = json!(changed);
        report["ok"] = changed.is_empty().into();
    }
    Ok(())
}

fn capture(project: &Project, flows: &[String], initial: &CompileAllResult) -> Result<Files> {
    let mut result = BTreeMap::new();
    result.insert("project.toml".into(), fs::read(&project.source)?);
    let mut read = |key: String, path: &Path| -> Result<()> {
        let path = project.checked_path(path)?;
        result.insert(key, fs::read(path)?);
        Ok(())
    };

    // Fingerprint compiler settings without committing local connection settings.
    if let Some(path) = &project.config_source {
        read("compiler.json".into(), path)?;
    }
    for slug in flows {
        let name = format!("{slug}.n8n.json");
        read(format!("workflows/{name}"), &project.workflows.join(name))?;
    }
    for name in initial
        .dependencies
        .keys()
        .filter_map(|key| key.strip_prefix("prompts/"))
    {
        read(format!("prompts/{name}"), &project.prompts.join(name))?;
    }
    for flow in project.flows.iter().filter(|flow| flow.record()) {
        if flow.lab {
            let name = format!("{}.md", flow.slug);
            read(format!("labs/{name}"), &project.labs.join(name))?;
        }
        let dir = project.checked_path(&project.cases.join(&flow.slug))?;
        if dir.exists() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if let Some(name) = entry
                    .file_name()
                    .to_str()
                    .filter(|name| name.ends_with(".case.json"))
                {
                    if !crate::project::safe_name(name) {
                        return Err(CliError::message("Invalid case filename"));
                    }
                    if !project
                        .checked_path(&entry.path())?
                        .starts_with(entry.path().parent().expect("case directory"))
                    {
                        return Err(CliError::message(format!(
                            "Case path escapes its directory: {name}"
                        )));
                    }
                    read(format!("cases/{}/{name}", flow.slug), &entry.path())?;
                }
            }
        }
    }
    Ok(result)
}

fn json_file(value: &impl serde::Serialize) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn cached(project: &Project, old: &Manifest, name: &str) -> Result<Option<Vec<u8>>> {
    Ok(publication::read(project, &project.output.join(name))?
        .filter(|bytes| old.files.get(name) == Some(&digest(bytes))))
}

fn find_recorder(explicit: Option<&Path>) -> Result<PathBuf> {
    let path = explicit
        .map(Path::to_owned)
        .or_else(|| std::env::var_os("N8N_RUST_RECORDER").map(PathBuf::from))
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/conformance/dist/record.js")
        });
    path.canonicalize().map_err(|error| {
        CliError::message(format!(
            "Cannot open the local recorder {}: {error}",
            path.display()
        ))
    })
}

fn tool_inputs(entry: &Path) -> Result<Files> {
    let mut inputs = BTreeMap::new();
    inputs.insert("entry".into(), fs::read(entry)?);
    if let Some(dir) = entry.parent() {
        for file in ["contract.js", "fake-openrouter.js", "types.js"] {
            if dir.join(file).is_file() {
                inputs.insert(file.into(), fs::read(dir.join(file))?);
            }
        }
        if let Some(root) = dir.parent() {
            for file in ["package-lock.json", "package.json"] {
                if root.join(file).is_file() {
                    inputs.insert(format!("recorder/{file}"), fs::read(root.join(file))?);
                }
            }
            let package = root.join("../../packages/n8n-nodes-rust");
            for file in [
                "package-lock.json",
                "package.json",
                "dist/BooleanParse.node.js",
                "dist/Callback.node.js",
                "dist/MDPrompt.node.js",
                "dist/OpenRouterDecision.node.js",
                "dist/markdown.utils.js",
                "dist/index.js",
            ] {
                if package.join(file).is_file() {
                    inputs.insert(format!("nodes/{file}"), fs::read(package.join(file))?);
                }
            }
        }
    }
    Ok(inputs)
}

fn self_contained(result: &CompileAllResult, slug: &str) -> bool {
    result
        .results
        .iter()
        .find(|r| r.flow == slug)
        .and_then(|r| r.ir.as_ref())
        .is_some_and(|ir| {
            independent(&ir.entry) && ir.joins.iter().all(|join| independent(&join.block))
        })
}

fn independent(block: &Block) -> bool {
    block.stmts.iter().all(|stmt| match stmt {
        Stmt::If { then, els, .. } => independent(then) && independent(els),
        Stmt::Node { op, .. } => !matches!(
            op.as_ref(),
            NodeOp::Agent { .. }
                | NodeOp::Chain { .. }
                | NodeOp::Http { .. }
                | NodeOp::Decision { .. }
        ),
        _ => true,
    })
}
