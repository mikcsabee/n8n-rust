//! Resolve editable cases before starting the reference recorder.
use crate::{
    error::CliError,
    project::{Flow, Project},
};
use n8n_rust_runtime::contract::InputContract;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EditableCase {
    #[serde(default)]
    inputs: Map<String, Value>,
    test: Option<String>,
    responses: Vec<Reply>,
    expected_failure_node: Option<String>,
    terminal: Option<String>,
    #[serde(default)]
    all_items: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    body: Value,
}

#[derive(Debug, Serialize)]
pub struct Scenario {
    pub inputs: Map<String, Value>,
    pub responses: Vec<Reply>,
}

#[derive(Debug, Serialize)]
pub struct PreparedCase {
    pub id: String,
    pub scenario: Scenario,
    pub expected_failure_node: Option<String>,
    pub terminal: Option<String>,
    pub all_items: bool,
}

pub fn prepare(
    project: &Project,
    flow: &Flow,
    contract: &InputContract,
    self_contained: bool,
) -> Result<Vec<PreparedCase>, CliError> {
    if !flow.record() {
        return Ok(Vec::new());
    }

    let dir = project.checked_path(&project.cases.join(&flow.slug))?;
    let mut cases = BTreeMap::new();
    if dir.exists() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".case.json"))
            else {
                continue;
            };
            let key = id.to_ascii_lowercase();
            if !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || !crate::project::safe_name(id)
                || cases.insert(key, (id.to_owned(), entry.path())).is_some()
            {
                return Err(CliError::message(format!(
                    "{}/{} is an invalid or duplicate case ID",
                    flow.slug, id
                )));
            }
        }
    }

    if cases.is_empty() {
        if !self_contained {
            return Err(CliError::message(format!(
                "{}/default requires a scripted case",
                flow.slug
            )));
        }
        let case = EditableCase {
            inputs: Map::new(),
            test: None,
            responses: Vec::new(),
            expected_failure_node: None,
            terminal: None,
            all_items: false,
        };
        return Ok(vec![resolve(project, flow, "default", case, contract)?]);
    }

    cases
        .into_values()
        .map(|(id, path)| {
            let path = project.checked_path(&path)?;
            if !path.starts_with(&dir) || !path.is_file() {
                return Err(CliError::message(format!(
                    "{}/{} is outside its case directory or is not a file",
                    flow.slug, id
                )));
            }
            let case = read_case(&path)
                .map_err(|error| CliError::message(format!("{}/{}: {error}", flow.slug, id)))?;
            resolve(project, flow, &id, case, contract)
        })
        .collect()
}

fn read_case(path: &Path) -> Result<EditableCase, CliError> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn resolve(
    project: &Project,
    flow: &Flow,
    id: &str,
    case: EditableCase,
    contract: &InputContract,
) -> Result<PreparedCase, CliError> {
    let invalid = |message: &str| CliError::message(format!("{}/{id}: {message}", flow.slug));
    for reply in &case.responses {
        if reply
            .path
            .as_ref()
            .is_some_and(|path| !path.starts_with('/'))
            || reply
                .status
                .is_some_and(|code| !(200..=599).contains(&code))
        {
            return Err(invalid("Invalid scripted path or status"));
        }
    }
    if case
        .expected_failure_node
        .as_ref()
        .is_some_and(|node| node.trim().is_empty())
    {
        return Err(invalid("Expected failure node cannot be empty"));
    }
    if case
        .terminal
        .as_ref()
        .is_some_and(|node| node.trim().is_empty())
    {
        return Err(invalid("Expected terminal node cannot be empty"));
    }
    let mut inputs = Map::new();
    if let Some(title) = case.test {
        let lab = project
            .lab(&flow.slug)
            .map_err(|error| invalid(&error.to_string()))?;
        let test = lab["tests"]
            .as_array()
            .and_then(|tests| tests.iter().find(|test| test["title"] == title));
        let declarations = test
            .and_then(|test| test["inputs"].as_object())
            .ok_or_else(|| invalid(&format!("Unknown lab test {title}")))?;
        inputs = crate::lab::inputs::for_contract(declarations, contract).0;
    }
    inputs.extend(case.inputs);
    contract
        .resolve(&Value::Object(inputs.clone()))
        .map_err(|error| invalid(&error.to_string()))?;
    Ok(PreparedCase {
        id: id.into(),
        scenario: Scenario {
            inputs,
            responses: case.responses,
        },
        expected_failure_node: case.expected_failure_node,
        terminal: case.terminal,
        all_items: case.all_items,
    })
}
