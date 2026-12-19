use n8n_rust_compiler::{
    CompileOptions, Config, DiagnosticCollector,
    compile::compile_with_rewrite,
    compile_all,
    frontend::prune::LiveGraph,
    rewrite::{GraphRewrite, History},
};
use std::{fs, path::Path, process::Command};

struct SingleParcel;
impl GraphRewrite for SingleParcel {
    fn rewrite(&self, g: &mut LiveGraph, _: &str, _: &mut DiagnosticCollector) -> Option<History> {
        let check = g.live.get_mut("Check").unwrap();
        if check.registry_key() == "n8n-nodes-base.aggregate@1" && check.parameters.is_empty() {
            check.r#type = "n8n-nodes-base.callback".into();
        }
        None
    }
}
#[test]
fn explicit_extension() {
    let source = include_str!("../../../examples/flows/parcel.n8n.json")
        .replace("booleanParse", "aggregate");
    let compile = |rewrite: Option<&dyn GraphRewrite>| {
        compile_with_rewrite(
            &source,
            "parcel",
            Path::new("../../examples/flows"),
            &Config::default(),
            rewrite,
        )
    };
    assert!(compile(None).diagnostics.iter().any(|d| d.code == "FC501"));
    assert!(compile(Some(&SingleParcel)).ir.is_some());
}

#[test]
fn package_aliases_preserve_hash() {
    let source = include_str!("../../../examples/flows/parcel.n8n.json");
    let package = source
        .replace("n8n-nodes-base.booleanParse", "n8n-nodes-rust.booleanParse")
        .replace("n8n-nodes-base.mdprompt", "n8n-nodes-rust.mdprompt");
    let compile = |s: &str| {
        n8n_rust_compiler::compile_workflow(
            s,
            "parcel",
            Path::new("../../examples/flows"),
            &Config::default(),
        )
    };
    let legacy = compile(source);
    let modern = compile(&package);
    assert_ne!(legacy.source_sha256, modern.source_sha256);
    assert_eq!(
        serde_json::to_value(legacy.ir.unwrap().entry).unwrap(),
        serde_json::to_value(modern.ir.unwrap().entry).unwrap()
    );
}

#[test]
fn rust_names() {
    use n8n_rust_compiler::emit::identifiers::{pascal, rust_name};
    assert_eq!(rust_name("parcel-post"), "parcel_post");
    assert_eq!(rust_name("parcel_post"), rust_name("Parcel-Post"));
    assert_eq!(rust_name("gen"), "gen_");
    assert_eq!(pascal("3-d"), "N3D");
}
#[test]
fn candidates() {
    let flows = Path::new("../../examples/flows").canonicalize().unwrap();
    let output = flows.parent().unwrap().join("generated");
    let result = compile_all(
        &flows,
        &Config::default(),
        &CompileOptions {
            output: Some(output),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(result.ok);
    assert!(result.files["prompts.rs"].contains("../flows/parcel.md"));
    assert_eq!(result.files.len(), 5);
    assert_eq!(result.dependencies.len(), 4);
    assert!(result.dependencies.contains_key("prompts/parcel.md"));
}

#[test]
#[ignore = "builds an isolated Cargo consumer offline"]
fn standalone() {
    let root = std::env::temp_dir().join(format!("parcel consumer {}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    let runtime = Path::new("../n8n-rust-runtime").canonicalize().unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[workspace]
[package]
name="parcel"
version="0.1.0"
edition="2024"
publish=false
[dependencies]
n8n-rust-runtime={{path='{}',default-features=false}}
serde={{version="1",features=["derive"]}}
serde_json="1"
async-trait="0.1"
tokio={{version="1",features=["macros","rt"]}}
"#,
            runtime.display()
        ),
    )
    .unwrap();
    let flows = root.join("examples/flows");
    fs::create_dir_all(&flows).unwrap();
    for name in [
        "parcel.n8n.json",
        "parcel.md",
        "survey.n8n.json",
        "routing.n8n.json",
    ] {
        fs::copy(
            Path::new("../../examples/flows").join(name),
            flows.join(name),
        )
        .unwrap();
    }
    let mut variant: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/flows/parcel.n8n.json")).unwrap();
    variant["nodes"][1]["parameters"]["jsonOutput"]=serde_json::Value::String(serde_json::json!({"text":"true","prompts":"parcel.md","gen":"a\\b\n\u{000c}\"","3-d":123456789012345u64}).to_string());
    for name in ["parcel-post", "3-d", "gen"] {
        fs::write(flows.join(format!("{name}.n8n.json")), variant.to_string()).unwrap();
    }
    let mut config = Config::default();
    config.inputs.insert("routing".into(), vec!["extra".into()]);
    config
        .input_types
        .insert("routing".into(), [("extra".into(), "number".into())].into());
    for layout in ["examples/generated", "src/generated"] {
        let output = root.join(layout);
        let result = compile_all(
            &flows,
            &config,
            &CompileOptions {
                output: Some(output.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(result.ok, "{:?}", result.results);
        assert!(!output.exists());
        fs::create_dir_all(&output).unwrap();
        fs::write(
            root.join("src/contract.json"),
            serde_json::to_vec(&result.contracts["routing"]).unwrap(),
        )
        .unwrap();
        for (name, file) in result.files {
            fs::write(output.join(name), file).unwrap()
        }
        fs::write(
            root.join("src/main.rs"),
            format!(
                "#[path=\"../{layout}/mod.rs\"] pub mod generated;\n{}",
                include_str!("support/consumer.rs")
            ),
        )
        .unwrap();
        assert!(
            Command::new(env!("CARGO"))
                .args(["run", "--offline", "--quiet"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::remove_dir_all(root).unwrap();
}
