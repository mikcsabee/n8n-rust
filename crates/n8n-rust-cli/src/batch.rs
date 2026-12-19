//! Local lab checks and repeated runs over the same resolved input source.
use crate::{
    engine::Engine,
    error::CliError,
    execution::{self, InputSource},
    project::Project,
};
use serde_json::{Value, json};
use std::io;

type Result<T> = std::result::Result<T, CliError>;

pub async fn lab(project: &Project, flow: Option<&str>, title: Option<&str>) -> Result<Value> {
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
        let tests = data["tests"].as_array().expect("project lab test list");
        for test in tests
            .iter()
            .filter(|test| title.is_none_or(|name| test["title"] == name))
        {
            let name = test["title"].as_str().expect("lab test title");
            let run = execution::direct(
                project,
                &flow.slug,
                InputSource::Test(name.into()),
                Some(Engine::Rust),
                false,
            )
            .await
            .unwrap_or_else(
                |error| json!({"ok":false,"status":"incomplete","error":error.to_string()}),
            );
            let mut checks = Vec::new();
            if let Some(expectations) = test["expectations"].as_array() {
                for row in expectations {
                    let field = row["field"].as_str().expect("lab expectation field");
                    let expected = row["expectation"].as_str().expect("lab expectation");
                    let actual = field
                        .split('.')
                        .try_fold(&run["outcomes"]["rust"]["output"], |value, key| {
                            value.get(key)
                        });
                    if row["check"] == "value" {
                        let expected: Value = serde_json::from_str(expected)?;
                        checks.push(json!({"field":field,"expected":expected,"actual":actual,
                            "status":if actual==Some(&expected){"pass"}else{"fail"}}));
                    } else {
                        checks.push(json!({"field":field,"status":"incomplete","reason":"No semantic judge adapter is configured"}));
                    }
                }
            }
            let passed = run["ok"] == true
                && !checks.is_empty()
                && checks.iter().all(|check| check["status"] == "pass");
            results
                .push(json!({"flow":flow.slug,"title":name,"ok":passed,"run":run,"checks":checks}));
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
) -> Result<Value> {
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
        runs.push(
            execution::direct(project, flow, input.clone(), Some(Engine::Rust), false).await?,
        );
    }
    let mut samples: Vec<_> = runs
        .iter()
        .filter_map(|run| run["outcomes"]["rust"]["executionMs"].as_u64())
        .collect();
    samples.sort_unstable();
    Ok(
        json!({"protocol":1,"flow":flow,"ok":runs.iter().all(|run|run["ok"]==true),
        "executionMs":{"min":samples.first(),"median":samples.get(samples.len()/2),"max":samples.last()},"runs":runs}),
    )
}
