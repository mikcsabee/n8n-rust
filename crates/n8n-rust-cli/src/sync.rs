//! Download configured exports, compile a staged copy and commit it with the outputs.
use crate::{
    engine::{bounded_json, client, endpoint},
    error::CliError,
    generate::{self, Scratch},
    project::Project,
    publication::{self, Files, Writer, digest},
    runner,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, CliError>;
fn error(message: impl Into<String>) -> CliError {
    CliError::message(message)
}

pub async fn sync(project: &Project, recorder: Option<&Path>, verify: bool) -> Result<Value> {
    if publication::read(project, &Writer::directory(project).join("pending.json"))?.is_some() {
        drop(Writer::lock(project)?);
    }
    let baseline = snapshot(project)?;
    let (host, key) = project.management()?;
    let (_, timeout) = project.hosted()?;
    let http = client(timeout)?;
    let mut report = json!({"ok":false,"downloaded":[],"published":false,"build":null,"replay":[]});
    let mut downloads = Files::new();
    let mut completed = Vec::new();
    for flow in &project.flows {
        let Some(id) = &flow.sync_id else { continue };
        let result = async {
            let url = endpoint(host, &["api", "v1", "workflows", id])?;
            let response = http
                .get(url)
                .header("X-N8N-API-KEY", &key)
                .send()
                .await
                .map_err(|error| {
                    if error.is_timeout() {
                        CliError::Http("Management request timed out".into())
                    } else if error.is_connect() {
                        CliError::Http(
                            "Cannot connect to the n8n management API. Check n8n.host and that n8n is running.".into(),
                        )
                    } else {
                        CliError::Http("Management request failed".into())
                    }
                })?;
            if !response.status().is_success() {
                return Err(error(format!(
                    "Management returned HTTP {}",
                    response.status().as_u16()
                )));
            }
            normalize(bounded_json(response).await?, id)
        }
        .await;
        match result {
            Ok(bytes) => {
                downloads.insert(format!("{}.n8n.json", flow.slug), bytes);
                completed.push(flow.slug.clone());
            }
            Err(error) => {
                report["downloaded"] = json!(completed);
                report["error"] = format!("{}: {error}", flow.slug).into();
                return Ok(report);
            }
        }
    }
    report["downloaded"] = json!(completed);
    if downloads.is_empty() {
        return Err(error("No workflow sync IDs are configured"));
    }
    report["downloadComplete"] = true.into();
    if let Err(failure) = install(project, recorder, &baseline, &downloads, &mut report) {
        report["error"] = failure.to_string().into();
        return Ok(report);
    }
    report["published"] = true.into();
    if verify {
        match runner::describe(project) {
            Ok(build) => report["build"] = build,
            Err(error) => {
                report["build"] = json!({"ok":false,"error":error.to_string()});
                return Ok(report);
            }
        }
        let manifest = publication::existing(project)?;
        let mut verified = Vec::new();
        for pair in manifest.pairs.keys() {
            let Some((slug, case)) = pair.split_once('/') else {
                continue;
            };
            if project
                .flows
                .iter()
                .any(|flow| flow.slug == slug && flow.compile)
            {
                verified.push(runner::replay(project, slug, case, false).unwrap_or_else(
                    |error| json!({"ok":false,"flow":slug,"case":case,"error":error.to_string()}),
                ));
            }
        }
        report["ok"] = verified.iter().all(|result| result["ok"] == true).into();
        report["replay"] = json!(verified);
    } else {
        report["ok"] = true.into();
    }
    Ok(report)
}

fn normalize(mut export: Value, id: &str) -> Result<Vec<u8>> {
    let object = export
        .as_object_mut()
        .ok_or_else(|| error("Management workflow response must be an object"))?;
    if object.get("id").and_then(Value::as_str) != Some(id)
        || !object.get("nodes").is_some_and(Value::is_array)
        || !object.get("connections").is_some_and(Value::is_object)
    {
        return Err(error(
            "Management workflow ID or shape did not match the request",
        ));
    }
    for field in [
        "createdAt",
        "updatedAt",
        "versionId",
        "activeVersionId",
        "versionCounter",
        "triggerCount",
        "shared",
        "usedCredentials",
        "scopes",
    ] {
        object.shift_remove(field);
    }
    let mut ordered = serde_json::Map::new();
    let mut keys: Vec<_> = object.keys().cloned().collect();
    keys.sort();
    for key in keys {
        ordered.insert(
            key.clone(),
            object.shift_remove(&key).expect("known export key"),
        );
    }
    let mut bytes = serde_json::to_vec_pretty(&ordered)?;
    bytes.push(b'\n');
    Ok(bytes)
}

type Snapshot = BTreeMap<PathBuf, Vec<u8>>;
fn snapshot(project: &Project) -> Result<Snapshot> {
    fn walk(project: &Project, path: &Path, files: &mut Snapshot) -> Result<()> {
        if project.checked_path(path)? != path {
            return Err(error("Linked sync input is unsupported"));
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if matches!(entry.file_name().to_str(), Some("node_modules" | ".git")) {
                continue;
            }
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(error("Linked sync input is unsupported"));
            }
            if kind.is_dir() {
                walk(project, &path, files)?;
            } else if kind.is_file() {
                files.insert(path.clone(), fs::read(path)?);
            }
        }
        Ok(())
    }
    let mut files = Snapshot::new();
    files.insert(project.source.clone(), fs::read(&project.source)?);
    if let Some(config) = &project.config_source {
        files.insert(config.clone(), fs::read(config)?);
    }
    for directory in [
        &project.workflows,
        &project.prompts,
        &project.labs,
        &project.cases,
    ] {
        if directory.is_dir() {
            walk(project, directory, &mut files)?;
        }
    }
    Ok(files)
}

fn install(
    project: &Project,
    recorder: Option<&Path>,
    baseline: &Snapshot,
    downloads: &Files,
    report: &mut Value,
) -> Result<()> {
    let writer = Writer::lock(project)?;
    if &snapshot(project)? != baseline {
        return Err(error("Project inputs changed during sync"));
    }
    let scratch = Scratch::new()?;
    let staged_root = scratch.0.join("project");
    let mapped = |path: &Path| {
        path.strip_prefix(&project.root)
            .map(|name| staged_root.join(name))
            .map_err(|_| error("Sync input is outside the configured project root"))
    };
    for (name, bytes) in baseline {
        if name == &project.source {
            continue;
        }
        let path = mapped(name)?;
        fs::create_dir_all(path.parent().expect("staged file parent"))?;
        fs::write(path, bytes)?;
    }
    let mut spec: toml::Table = toml::from_str(
        std::str::from_utf8(&baseline[&project.source])
            .map_err(|_| error("Project TOML is not UTF-8"))?,
    )
    .map_err(|_| error("Invalid project TOML"))?;
    spec.insert("project_root".into(), toml::Value::String("project".into()));
    let mut staged = project.clone();
    staged.root = staged_root.clone();
    staged.source = scratch.0.join("project.toml");
    fs::write(
        &staged.source,
        toml::to_string(&spec).map_err(|_| error("Cannot stage project TOML"))?,
    )?;
    staged.config_source = project.config_source.as_deref().map(mapped).transpose()?;
    staged.workflows = mapped(&project.workflows)?;
    staged.prompts = mapped(&project.prompts)?;
    staged.labs = mapped(&project.labs)?;
    staged.cases = mapped(&project.cases)?;
    staged.output = mapped(&project.output)?;
    // Empty directories are also part of a valid staged project.
    for dir in [
        &staged.workflows,
        &staged.prompts,
        &staged.labs,
        &staged.cases,
    ] {
        fs::create_dir_all(dir)?;
    }
    for (file, bytes) in downloads {
        fs::write(staged.workflows.join(file), bytes)?;
    }
    let generation = generate::compile(&staged, false, false, recorder)?;
    report["compile"] = generation.clone();
    if generation["ok"] != true {
        return Err(error("Staged workflow generation failed"));
    }
    let manifest = publication::existing(&staged)?;
    let mut files = Files::new();
    for (name, expected) in &manifest.files {
        let bytes = fs::read(staged.output.join(name))?;
        if digest(&bytes) != *expected {
            return Err(error("Staged generation changed"));
        }
        files.insert(name.clone(), bytes);
    }
    files.insert(
        publication::MANIFEST.into(),
        fs::read(staged.output.join(publication::MANIFEST))?,
    );
    let old = publication::existing(project)?;
    let changed = publication::differences(project, &old, &files)?;
    if &snapshot(project)? != baseline {
        return Err(error("Project inputs changed before sync publication"));
    }
    writer.publish_with_sources(&files, &changed, &old, downloads)?;
    report["changedPaths"] = json!(changed);
    Ok(())
}
