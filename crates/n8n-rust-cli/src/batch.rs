//! Local lab checks and repeated runs over the same resolved input source.
use crate::{
    engine::Engine,
    error::CliError,
    execution::{self, InputSource},
    lab::markdown::ValuePredicate,
    project::Project,
};
use serde_json::{Value, json};
use std::io;

type Result<T> = std::result::Result<T, CliError>;

pub async fn lab(
    project: &Project,
    flow: Option<&str>,
    title: Option<&str>,
    engine: Engine,
) -> Result<Value> {
    let outcome = match engine {
        Engine::Rust => "rust",
        Engine::N8n => "n8n",
    };
    let flows: Vec<_> = project
        .flows
        .iter()
        .filter(|entry| entry.lab && flow.is_none_or(|slug| slug == entry.slug))
        .collect();
    if flows.is_empty() {
        return Err(CliError::message("No matching lab flow"));
    }
    let mut results = Vec::new();
    for flow in flows {
        let data = project.lab(&flow.slug)?;
        let models = project
            .config
            .known_models
            .as_deref()
            .filter(|models| !models.is_empty())
            .filter(|_| {
                execution::contract(project, flow, true, matches!(engine, Engine::Rust)).is_ok_and(
                    |(contract, _, _)| contract.fields.iter().any(|field| field.name == "model"),
                )
            });
        let tests = data["tests"].as_array().expect("project lab test list");
        for test in tests
            .iter()
            .filter(|test| title.is_none_or(|name| test["title"] == name))
        {
            let name = test["title"].as_str().expect("lab test title");
            for model in models.map_or_else(
                || vec![None],
                |models| models.iter().map(|model| Some(model.as_str())).collect(),
            ) {
                let run = execution::direct_lab_model(
                    project,
                    &flow.slug,
                    InputSource::Test(name.into()),
                    Some(engine),
                    false,
                    model,
                )
                .await
                .unwrap_or_else(
                    |error| json!({"ok":false,"status":"incomplete","error":error.to_string()}),
                );
                let model = model.or_else(|| run["model"].as_str());
                let mut checks = Vec::new();
                let output = run["outcomes"][outcome]
                    .get("output")
                    .filter(|_| run["ok"] == true);
                if let Some(expectations) = test["expectations"].as_array() {
                    let (scores, judge_error) = if let Some(output) = output {
                        match crate::lab::judge::scores(
                            project,
                            engine,
                            model,
                            output,
                            expectations,
                        )
                        .await
                        {
                            Ok(scores) => (scores, None),
                            Err(error) => (Default::default(), Some(error.to_string())),
                        }
                    } else {
                        (Default::default(), None)
                    };
                    for (index, row) in expectations.iter().enumerate() {
                        let field = row["field"].as_str().expect("lab expectation field");
                        let expected = row["expectation"].as_str().expect("lab expectation");
                        let Some(output) = output else {
                            checks.push(
                                json!({"field":field,"expected":expected,"status":"incomplete",
                            "reason":"The workflow did not return an output"}),
                            );
                            continue;
                        };
                        let actual = field
                            .split('.')
                            .try_fold(output, |value, key| value.get(key));
                        if row["check"] == "value" {
                            let predicate = ValuePredicate::parse(expected)
                                .ok_or_else(|| CliError::message("Invalid lab predicate"))?;
                            let expected = serde_json::from_str::<Value>(expected)
                                .unwrap_or_else(|_| json!(expected));
                            checks.push(json!({"field":field,"expected":expected,"actual":actual,
                            "status":if predicate.matches(actual){"pass"}else{"fail"}}));
                        } else if let Some(score) = scores.get(&index) {
                            checks.push(json!({"field":field,"expected":expected,"actual":actual,"score":score,
                            "status":if *score >= 0.5 {"pass"} else {"fail"}}));
                        } else {
                            checks.push(json!({"field":field,"expected":expected,"status":"incomplete",
                            "reason":judge_error.as_deref().unwrap_or("No semantic verdict was returned")}));
                        }
                    }
                }
                let passed = run["ok"] == true
                    && !checks.is_empty()
                    && checks.iter().all(|check| check["status"] == "pass");
                results.push(json!({"flow":flow.slug,"title":name,"model":model,"ok":passed,"run":run,"checks":checks}));
            }
        }
    }
    if results.is_empty() {
        return Err(CliError::message("No matching lab tests"));
    }
    Ok(json!({"protocol":1,"ok":results.iter().all(|result|result["ok"]==true),"results":results}))
}

pub async fn perf(
    project: &Project,
    flow: &str,
    input: InputSource,
    iterations: u16,
    engine: Engine,
) -> Result<Value> {
    let outcome = match engine {
        Engine::Rust => "rust",
        Engine::N8n => "n8n",
    };
    if iterations == 0 || iterations > 100 {
        return Err(CliError::message("Expected 1 to 100 iterations"));
    }
    let input = match input {
        InputSource::File(path) => {
            let (bytes, overflow) = if path.as_os_str() == "-" {
                crate::recorder::read_bounded(io::stdin().lock())?
            } else {
                crate::recorder::read_bounded(std::fs::File::open(path)?)?
            };
            if overflow {
                return Err(CliError::message("Input exceeded 8 MiB"));
            }
            InputSource::Value(serde_json::from_slice(&bytes)?)
        }
        input => input,
    };
    let mut runs = Vec::new();
    for _ in 0..iterations {
        runs.push(execution::direct(project, flow, input.clone(), Some(engine), false).await?);
    }
    let mut samples: Vec<_> = runs
        .iter()
        .filter_map(|run| run["outcomes"][outcome]["executionMs"].as_u64())
        .collect();
    samples.sort_unstable();
    Ok(
        json!({"protocol":1,"flow":flow,"ok":runs.iter().all(|run|run["ok"]==true),
        "executionMs":{"min":samples.first(),"median":samples.get(samples.len()/2),"max":samples.last()},"runs":runs}),
    )
}
