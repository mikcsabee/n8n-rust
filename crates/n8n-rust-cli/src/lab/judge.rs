use crate::{
    engine::{Engine, Hosted},
    error::CliError,
    project::Project,
};
use n8n_rust_runtime::llm::{ChatModel, DecisionRequest, RigOpenRouter};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) async fn scores(
    project: &Project,
    engine: Engine,
    model: Option<&str>,
    output: &Value,
    rows: &[Value],
) -> Result<BTreeMap<usize, f64>, CliError> {
    let questions: Vec<_> = rows.iter().enumerate()
        .filter(|(_, row)| row["check"] == "semantic")
        .map(|(index, row)| {
            let field = row["field"].as_str().unwrap_or_default();
            let expectation = row["expectation"].as_str().unwrap_or_default();
            (index, json!({
                "key":format!("expectation-{index}"),"field":field,"expectation":expectation,"check":"semantic",
                "question":{
                    "type":"noul",
                    "instructions":format!("Does the '{field}' field of the workflow output satisfy this expectation: {expectation}?"),
                    "criteria":{"true":format!("The '{field}' field satisfies the expectation."),"false":format!("The '{field}' field does not satisfy the expectation.")}
                }
            }))
        }).collect();
    let mut scores = BTreeMap::new();
    if questions.is_empty() {
        return Ok(scores);
    }
    let mut state = output.clone();
    if let Some(fields) = state.as_object_mut() {
        for value in fields.values_mut() {
            if let Some(text) = value.as_str().filter(|text| text.len() > 2048) {
                *value = json!(format!("<<stripped {} characters>>", text.len()));
            }
        }
    }
    match engine {
        Engine::Rust => {
            let (Some(key), Some(judge_model)) = (
                project.lab_execution.api_key(),
                &project.lab_execution.judge_model,
            ) else {
                return Ok(scores);
            };
            let client = RigOpenRouter::new(project.lab_execution.provider_base()?, &key);
            for (index, row) in questions {
                let id = row["key"].as_str().expect("lab question key");
                let request = DecisionRequest {
                    model: judge_model.clone(),
                    state: state.clone(),
                    questions: json!({(id):row["question"]}),
                    options: Default::default(),
                };
                let result = client
                    .decide(&request)
                    .await
                    .map_err(|error| CliError::message(error.to_string()))?;
                if let Some(score) = probability(&result["answers"][id]["noul"]) {
                    scores.insert(index, score);
                }
            }
        }
        Engine::N8n => {
            let Some(judge) = &project.lab_execution.hosted_judge_flow else {
                return Ok(scores);
            };
            let flow = project
                .flows
                .iter()
                .find(|flow| flow.slug == *judge)
                .ok_or_else(|| CliError::message("Unknown hosted lab judge flow"))?;
            let host = Hosted::prepare(project, flow)?;
            let payload = json!({"model":model,"output":serde_json::to_string(&state)?,
                "expectations":questions.iter().map(|(_, row)| row).collect::<Vec<_>>()});
            let result = host.execute(project, &payload, false).await;
            if result["status"] != "success" {
                return Err(CliError::message(format!(
                    "Hosted lab judge failed: {}",
                    result["error"].as_str().unwrap_or("No verdicts returned")
                )));
            }
            if let Some(verdicts) = result["output"].as_array() {
                for (index, question) in questions {
                    if let Some(score) = verdicts
                        .iter()
                        .find(|row| row["key"] == question["key"])
                        .and_then(|row| probability(&row["score"]))
                    {
                        scores.insert(index, score);
                    }
                }
            }
        }
    }
    Ok(scores)
}

fn probability(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|score| (0.0..=1.0).contains(score))
}
