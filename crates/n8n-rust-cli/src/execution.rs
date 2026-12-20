//! Input preparation and results shared by direct execution and comparison.
use crate::{
    engine::{Engine, Hosted},
    error::CliError,
    project::{Flow, Project},
    publication::{self, Writer, digest},
    runner,
};
use n8n_rust_runtime::{
    contract::InputContract,
    testing::{Scenario, sort_keys},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, CliError>;
fn error(message: impl Into<String>) -> CliError {
    CliError::message(message)
}

#[derive(Clone)]
pub enum InputSource {
    Value(Value),
    File(PathBuf),
    Scenario(String),
    Test(String),
}

fn read_input(
    project: &Project,
    flow: &Flow,
    source: InputSource,
) -> Result<(Value, Option<Scenario>, bool)> {
    match source {
        InputSource::Value(value) => Ok((value, None, false)),
        InputSource::File(path) => {
            let (bytes, overflow) = if path == Path::new("-") {
                crate::recorder::read_bounded(io::stdin().lock())?
            } else {
                crate::recorder::read_bounded(fs::File::open(path)?)?
            };
            if overflow {
                return Err(error("Input exceeded 8 MiB"));
            }
            Ok((serde_json::from_slice(&bytes)?, None, false))
        }
        InputSource::Scenario(id) => {
            let scenario = runner::scenario(project, &flow.slug, &id)?;
            Ok((scenario.inputs.clone(), Some(scenario), false))
        }
        InputSource::Test(title) => {
            let lab = project.lab(&flow.slug)?;
            let found = lab["tests"]
                .as_array()
                .and_then(|tests| tests.iter().find(|test| test["title"] == title))
                .ok_or_else(|| error(format!("Unknown lab test {title}")))?;
            Ok((found["inputs"].clone(), None, true))
        }
    }
}

pub(crate) fn contract(
    project: &Project,
    flow: &Flow,
    live_prompts: bool,
    compiled_snapshot: bool,
) -> Result<(InputContract, Option<String>, Option<String>)> {
    let _lock = Writer::read_lock(project)?;
    if compiled_snapshot {
        return compiled_contract(
            project,
            flow,
            &publication::existing(project)?,
            live_prompts,
        );
    }
    let source =
        project.checked_path(&project.workflows.join(format!("{}.n8n.json", flow.slug)))?;
    let revision = if source.is_file() {
        Some(digest(&fs::read(source)?))
    } else {
        None
    };
    if let Some(adapter) = &flow.input_contract {
        let path = project.checked_path(&project.root.join(adapter))?;
        return Ok((serde_json::from_slice(&fs::read(path)?)?, revision, None));
    }
    let manifest = publication::existing(project)?;
    let workflow_key = format!("workflows/{}.n8n.json", flow.slug);
    if revision
        .as_ref()
        .is_none_or(|rev| manifest.inputs.get(&workflow_key) != Some(rev))
    {
        return Err(error(
            "No fresh generated input contract. Compile the flow or configure input_contract.",
        ));
    }
    if manifest.inputs.get("compiler-options")
        != Some(&digest(&serde_json::to_vec(&project.config)?))
    {
        return Err(error(
            "Generated input contract uses older compiler settings",
        ));
    }
    compiled_contract(project, flow, &manifest, live_prompts)
}

fn compiled_contract(
    project: &Project,
    flow: &Flow,
    manifest: &publication::Manifest,
    live_prompts: bool,
) -> Result<(InputContract, Option<String>, Option<String>)> {
    let revision = manifest
        .inputs
        .get(&format!("workflows/{}.n8n.json", flow.slug))
        .cloned();
    let bytes=publication::read(project,&project.output.join("contracts.json"))?
        .filter(|data|manifest.files.get("contracts.json")==Some(&digest(data)))
        .ok_or_else(||error("No verified generated input contract. Compile the flow or configure input_contract."))?;
    let mut contracts: BTreeMap<String, InputContract> = serde_json::from_slice(&bytes)?;
    let contract = contracts
        .remove(&flow.slug)
        .ok_or_else(|| error("Flow has no generated input contract"))?;
    let mut prompts = BTreeMap::new();
    for (name, expected) in &manifest.inputs {
        if let Some(key) = name.strip_prefix("prompts/") {
            // These are logical paths under the declared root.
            let path = project.checked_path(&project.prompts.join(key))?;
            if !path.starts_with(&project.prompts) {
                return Err(error("Prompt is outside its root"));
            }
            let actual = digest(&fs::read(path)?);
            if !live_prompts && &actual != expected {
                return Err(error("Generated prompts are stale"));
            }
            prompts.insert(name, actual);
        }
    }
    Ok((
        contract,
        revision,
        Some(digest(&serde_json::to_vec(&prompts)?)),
    ))
}

fn pointer(path: &str, key: &str) -> String {
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn local_path(value: &str) -> bool {
    Path::new(value).is_absolute()
        || value.starts_with(['/', '\\'])
        || value.starts_with("file://")
        || value.as_bytes().get(1) == Some(&b':')
            && value
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
}

fn hosted_input(flow: &Flow, input: &Value) -> Result<(Value, Vec<String>)> {
    fn clean(value: &Value, path: &str, omitted: &mut Vec<String>) -> Option<Value> {
        match value {
            Value::String(value) if local_path(value) => {
                omitted.push(path.into());
                None
            }
            Value::Object(object) => {
                let mut out = serde_json::Map::new();
                for (key, value) in object {
                    let path = pointer(path, key);
                    let policy = key.to_ascii_lowercase().replace(['-', '_'], "");
                    if matches!(
                        policy.as_str(),
                        "apikey"
                            | "n8napikey"
                            | "xn8napikey"
                            | "authorization"
                            | "credentials"
                            | "localpath"
                            | "responsequeue"
                            | "responses"
                    ) {
                        omitted.push(path);
                    } else if let Some(value) = clean(value, &path, omitted) {
                        out.insert(key.clone(), value);
                    }
                }
                Some(Value::Object(out))
            }
            Value::Array(values) => Some(Value::Array(
                values
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        clean(value, &pointer(path, &i.to_string()), omitted).unwrap_or(Value::Null)
                    })
                    .collect(),
            )),
            value => Some(value.clone()),
        }
    }
    let mut omitted = Vec::new();
    let mut payload = clean(input, "", &mut omitted).expect("input is an object");
    if let Some(Value::String(prompt)) = payload.get_mut("prompts") {
        let valid = |name: &str| {
            !name.is_empty()
                && name.split('/').all(|segment| {
                    crate::project::safe_name(segment) && !matches!(segment, "." | "..")
                })
        };
        if !valid(prompt) {
            return Err(error("Expected a relative hosted prompt reference"));
        }
        if let Some(prefix) = &flow.hosted_prompt_prefix {
            if !valid(prefix) {
                return Err(error("Invalid hosted prompt prefix"));
            }
            *prompt = format!("{prefix}/{prompt}");
        }
    }
    Ok((payload, omitted))
}

fn differences(
    left: Option<&Value>,
    right: Option<&Value>,
    path: &str,
    ignore: &BTreeSet<&str>,
    out: &mut Vec<Value>,
) {
    if ignore.contains(path) || left == right || out.len() >= 1024 {
        return;
    }
    match (left,right) {
        (Some(Value::Object(left)),Some(Value::Object(right)))=>{
            let keys:BTreeSet<_>=left.keys().chain(right.keys()).collect();
            for key in keys{differences(left.get(key),right.get(key),&pointer(path,key),ignore,out);}
        }
        (Some(Value::Array(left)),Some(Value::Array(right)))=>{
            for i in 0..left.len().max(right.len()){differences(left.get(i),right.get(i),&pointer(path,&i.to_string()),ignore,out);}
        }
        _=>out.push(json!({"path":path,"rust":left,"n8n":right,"rustPresent":left.is_some(),"n8nPresent":right.is_some()})),
    }
}

pub async fn direct(
    project: &Project,
    slug: &str,
    source: InputSource,
    engine: Option<Engine>,
    trace: bool,
) -> Result<Value> {
    direct_lab_model(project, slug, source, engine, trace, None).await
}

pub(crate) async fn direct_lab_model(
    project: &Project,
    slug: &str,
    source: InputSource,
    engine: Option<Engine>,
    trace: bool,
    model: Option<&str>,
) -> Result<Value> {
    let rust = !matches!(engine, Some(Engine::N8n));
    let hosted = !matches!(engine, Some(Engine::Rust));
    let flow = project
        .flows
        .iter()
        .find(|flow| flow.slug == slug)
        .ok_or_else(|| error("Unknown flow"))?;
    if rust && !flow.compile {
        return Err(error("Flow is not compiled"));
    }
    if !flow
        .compare_ignore
        .iter()
        .all(|path| path.is_empty() || path.starts_with('/'))
    {
        return Err(error("compare_ignore entries must be JSON pointers"));
    }
    let host = if hosted {
        Some(Hosted::prepare(project, flow)?)
    } else {
        None
    };
    let lab_input = matches!(&source, InputSource::Test(_));
    let compiled_snapshot = rust && !hosted && lab_input;
    let (mut input, scenario, live_prompts) = read_input(project, flow, source)?;
    let snapshot = if compiled_snapshot {
        Some(runner::Session::prepare(project, live_prompts, true)?)
    } else {
        None
    };
    let (contract, revision, prompt_identity) = match &snapshot {
        Some(session) => compiled_contract(project, flow, session.manifest(), live_prompts)?,
        None => contract(project, flow, live_prompts, false)?,
    };
    let mut warnings = Vec::new();
    if lab_input {
        let declarations = input
            .as_object()
            .ok_or_else(|| error("Expected lab variables"))?;
        let (mut inputs, ignored) = crate::lab::inputs::for_contract(declarations, &contract);
        if let Some(model) = model {
            inputs.insert("model".into(), Value::String(model.into()));
        }
        input = Value::Object(inputs);
        if !ignored.is_empty() {
            warnings.push(format!(
                "Lab variables outside the workflow contract: {}",
                ignored.join(", ")
            ));
        }
    }
    let resolved = contract
        .resolve(&input)
        .map_err(|error| CliError::message(error.to_string()))?;
    let (mut payload, omitted) = if hosted {
        hosted_input(flow, &resolved)?
    } else {
        (Value::Null, Vec::new())
    };
    if hosted
        && lab_input
        && project.lab_execution.hosted_local_prompts
        && let Some(prompt) = resolved.get("prompts").and_then(Value::as_str)
    {
        let url =
            reqwest::Url::parse(project.hosted()?.0).map_err(|_| error("Invalid n8n host URL"))?;
        if !crate::project::is_loopback(&url) {
            return Err(error(
                "Local prompt paths are available only for loopback n8n",
            ));
        }
        let path = project.checked_path(&project.prompts.join(prompt))?;
        if !path.starts_with(&project.prompts) || !path.is_file() {
            return Err(error(
                "The hosted lab prompt is outside the configured prompts directory or missing",
            ));
        }
        let path = path.to_string_lossy().replace('\\', "/");
        payload["prompts"] = if let Some(unc) = path.strip_prefix("//?/UNC/") {
            format!("//{unc}").into()
        } else {
            path.strip_prefix("//?/").unwrap_or(&path).into()
        };
    }
    let session = if rust && snapshot.is_none() {
        Some(runner::Session::prepare(project, live_prompts, false)?)
    } else {
        snapshot
    };
    let resolved = if let Some(session) = &session {
        session.validate(slug, resolved)?
    } else {
        resolved
    };

    let mut outcomes = serde_json::Map::new();
    if let Some(session) = session {
        let mut result = session.execute(slug, resolved.clone(), scenario, trace);
        result["revision"] = json!(revision);
        result["promptIdentity"] = json!(prompt_identity);
        outcomes.insert("rust".into(), result);
    }
    if let Some(host) = host {
        let mut result = host.execute(project, &payload, trace).await;
        result["transportOmitted"] = json!(omitted);
        outcomes.insert("n8n".into(), result);
    }
    let first_differing_node = outcomes
        .get("rust")
        .and_then(|result| result["trace"]["nodes"].as_array())
        .zip(
            outcomes
                .get("n8n")
                .and_then(|result| result["trace"]["nodes"].as_array()),
        )
        .and_then(|(local, remote)| {
            let start = local.first()?;
            let remote = remote
                .iter()
                .position(|node| node == start)
                .map(|offset| &remote[offset..])?;
            (0..local.len().max(remote.len()))
                .find(|&index| local.get(index) != remote.get(index))
                .map(|index| json!({"rust":local.get(index),"n8n":remote.get(index)}))
        });
    let mut changes = Vec::new();
    let status = if rust && hosted {
        let local = &outcomes["rust"];
        let remote = &outcomes["n8n"];
        for (field, description) in [
            ("revision", "workflow revision"),
            ("promptIdentity", "prompt identity"),
        ] {
            if local[field].is_null() || remote[field].is_null() {
                warnings.push(format!("Unknown {description}"));
            } else if local[field] != remote[field] {
                warnings.push(format!("Different {description}"));
            }
        }
        if local["status"] == "success" && remote["status"] == "success" {
            let ignore = flow.compare_ignore.iter().map(String::as_str).collect();
            differences(
                local.get("output"),
                remote.get("output"),
                "",
                &ignore,
                &mut changes,
            );
            if changes.is_empty() {
                "match"
            } else {
                "difference"
            }
        } else {
            "incomplete"
        }
    } else if outcomes
        .values()
        .all(|result| result["status"] == "success")
    {
        "success"
    } else {
        "incomplete"
    };
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Ok(
        json!({"protocol":1,"runId":format!("{}-{}",std::process::id(),start.as_nanos()),"flow":slug,
        "inputFingerprint":digest(&serde_json::to_vec(&sort_keys(&resolved))?),
        "model":if lab_input {resolved.get("model").cloned()} else {None},
        "provider":if !rust {"hosted"} else if lab_input && project.lab_execution.api_key().is_some() {"openrouter"} else {"offline"},"status":status,"ok":matches!(status,"match"|"success"),
        "outcomes":outcomes,"differences":changes,"ignoredFields":flow.compare_ignore,"firstDifferingNode":first_differing_node,"warnings":warnings}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn differences_preserve_array_order_types_and_escaped_keys() {
        let local = json!({"ignored":false,"nested":{"a/b~c":[true,1]}});
        let hosted = json!({"nested":{"a/b~c":[1,true]},"ignored":true});
        let mut result = Vec::new();
        differences(
            Some(&local),
            Some(&hosted),
            "",
            &BTreeSet::from(["/ignored"]),
            &mut result,
        );
        assert_eq!(result.len(), 2);
        assert_eq!(result[0]["path"], "/nested/a~1b~0c/0");
        assert_eq!(result[0]["rust"], true);
        assert_eq!(result[0]["n8n"], 1);
    }
}
