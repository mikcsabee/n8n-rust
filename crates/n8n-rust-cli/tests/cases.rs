use n8n_rust_cli::{cases, project::Project};
use n8n_rust_compiler::{CompileOptions, compile_all};
use serde_json::json;
use std::{fs, path::PathBuf};

#[test]
fn prepares_catalog_cases_in_order() {
    let project = Project::load(Some(PathBuf::from("../../n8n-rust.example.toml"))).unwrap();
    let result = compile_all(
        &project.workflows,
        &project.config,
        &CompileOptions::default(),
    )
    .unwrap();
    let parcel = cases::prepare(
        &project,
        &project.flows[0],
        &result.contracts["parcel"],
        true,
    )
    .unwrap();
    assert_eq!(
        parcel
            .iter()
            .map(|case| case.id.as_str())
            .collect::<Vec<_>>(),
        ["default", "lab", "override"]
    );
    assert_eq!(parcel[0].scenario.inputs, serde_json::Map::new());
    assert_eq!(parcel[1].scenario.inputs["text"], "false");
    assert_eq!(parcel[2].scenario.inputs["text"], "false");
    let survey = cases::prepare(
        &project,
        &project.flows[2],
        &result.contracts["survey"],
        false,
    )
    .unwrap();
    assert_eq!(survey[0].expected_failure_node.as_deref(), Some("Assess"));
    assert_eq!(survey[1].scenario.responses.len(), 1);
}

#[test]
#[ignore = "requires the built local n8n recorder"]
fn records_prepared_survey_cases() {
    let project = Project::load(Some(PathBuf::from("../../n8n-rust.example.toml"))).unwrap();
    let result = compile_all(
        &project.workflows,
        &project.config,
        &CompileOptions::default(),
    )
    .unwrap();
    let flow = &project.flows[2];
    let contract = &result.contracts["survey"];
    let cases = cases::prepare(&project, flow, contract, false).unwrap();
    for case in cases {
        let bytes = n8n_rust_cli::recorder::record(
            std::path::Path::new("../../tools/conformance/dist/record.js"),
            &project.workflows.join("survey.n8n.json"),
            &project.prompts,
            &case,
            contract,
            &result.dependencies["workflows/survey.n8n.json"],
        )
        .unwrap();
        let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        if case.id == "failure" {
            assert_eq!(data["result"]["error"]["node"], "Assess");
        } else {
            assert_eq!(data["result"]["output"]["stats"]["average"], 0.88);
        }
    }
}

#[test]
fn empty_catalog_directory_defaults_only_for_self_contained_flows() {
    let mut project = Project::load(Some(PathBuf::from("../../n8n-rust.example.toml"))).unwrap();
    let result = compile_all(
        &project.workflows,
        &project.config,
        &CompileOptions::default(),
    )
    .unwrap();
    let scratch = project
        .root
        .join("target")
        .join(format!("case-tests-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    project.cases = scratch.clone();
    let contract = &result.contracts["parcel"];
    let flow = &project.flows[0];
    assert!(
        cases::prepare(&project, flow, contract, false)
            .unwrap_err()
            .to_string()
            .contains("parcel/default")
    );
    assert_eq!(
        cases::prepare(&project, flow, contract, true).unwrap()[0].id,
        "default"
    );

    let dir = scratch.join("parcel");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("override.case.json"),
        json!({"test":"Still in transit","inputs":{"text":"true"},"responses":[]}).to_string(),
    )
    .unwrap();
    let resolved = cases::prepare(&project, flow, contract, true).unwrap();
    assert_eq!(resolved[0].scenario.inputs["text"], "true");
    for invalid in [
        json!({"test":"Missing title","responses":[]}),
        json!({"inputs":{"text":null},"responses":[]}),
        json!({"responses":[{"status":900}]}),
    ] {
        fs::write(dir.join("override.case.json"), invalid.to_string()).unwrap();
        assert!(
            cases::prepare(&project, flow, contract, true)
                .unwrap_err()
                .to_string()
                .contains("parcel/override")
        );
    }
    fs::remove_dir_all(scratch).unwrap();
}
