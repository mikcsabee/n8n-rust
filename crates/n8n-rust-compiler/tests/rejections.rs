use n8n_rust_compiler::{CompileOptions, Config, compile_all};
use std::path::Path;
#[test]
fn rejects_with_attribution_and_no_candidates() {
    let result = compile_all(
        Path::new("tests/rejections"),
        &Config::default(),
        &CompileOptions {
            output: Some("target/unused".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!result.ok);
    assert!(result.files.is_empty());
    for (slug, code, node) in [
        ("version", "FC201", "Result"),
        ("parameter", "FC205", "Result"),
        ("fan-out", "FC203", "Inputs"),
        ("expression", "FC306", "Result"),
        ("structure", "FC210", "Inputs"),
    ] {
        let flow = result.results.iter().find(|f| f.flow == slug).unwrap();
        assert!(
            flow.diagnostics
                .iter()
                .any(|d| d.code == code && d.node.as_deref() == Some(node)),
            "{slug}: {:?}",
            flow.diagnostics
        );
    }
}

#[test]
fn reject_unsupported_nested_parameters() {
    let source = include_str!("../../../examples/flows/routing.n8n.json");
    for invalid in [
        source.replace("\"operation\": \"true\"", "\"operation\": \"unsupported\""),
        source.replace("\"type\": \"string\"", "\"type\": \"unsupported\""),
    ] {
        let result = n8n_rust_compiler::compile_workflow(
            &invalid,
            "routing",
            Path::new("."),
            &Config::default(),
        );
        assert!(
            result.diagnostics.iter().any(|d| d.code == "FC205"),
            "{:?}",
            result.diagnostics
        );
    }
}

#[test]
fn reject_collisions_before_opening_files() {
    for names in [
        vec!["parcel-post", "parcel_post"],
        vec!["Test", "test"],
        vec!["mod"],
        vec!["prompts"],
        vec!["../x"],
    ] {
        let options = CompileOptions {
            flows: Some(names.into_iter().map(String::from).collect()),
            ..Default::default()
        };
        let error = compile_all(Path::new("absent"), &Config::default(), &options).unwrap_err();
        assert!(error.to_string().contains("slug"));
    }
}
