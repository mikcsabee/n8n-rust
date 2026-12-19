use serde_json::Value;
use std::{fs, path::Path, process::Command};

#[test]
fn same_binary_two_catalogs() {
    let root = std::env::temp_dir().join(format!("second parcel project {}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("n8n-rust.toml");
    let dir = root.join("examples/flows/lab");
    fs::create_dir_all(&dir).unwrap();
    let example = Path::new("../../n8n-rust.example.toml")
        .canonicalize()
        .unwrap();
    let spec = fs::read_to_string(&example)
        .unwrap()
        .split("\n[[flows]]")
        .take(2)
        .collect::<Vec<_>>()
        .join("\n[[flows]]")
        .replace("Parcel check", "Second parcel")
        .replace("examples/generated", "backend/src/generated")
        + "\n[n8n]\napi_key='never-expose'\n";
    fs::write(&file, &spec).unwrap();
    let execute = |args: &[&str], env: Option<&Path>, code: i32| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_n8n-rust"));
        cmd.current_dir(&dir)
            .env_remove("N8N_RUST_PROJECT")
            .arg("--json")
            .args(args);
        if let Some(path) = env {
            cmd.env("N8N_RUST_PROJECT", path);
        }
        let result = cmd.output().unwrap();
        let text = String::from_utf8(result.stdout).unwrap();
        assert_eq!(result.status.code(), Some(code), "{text}");
        assert!(!text.contains("never-expose"));
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let describe = ["project", "describe"];
    assert!(
        execute(&describe, None, 1)["error"]
            .as_str()
            .unwrap()
            .contains("Missing")
    );
    let workflow = include_str!("../../../examples/flows/parcel.n8n.json")
        .replace(".json.text", ".json.unknown");
    fs::write(dir.parent().unwrap().join("parcel.n8n.json"), workflow).unwrap();
    fs::copy(
        "../../examples/flows/parcel.md",
        dir.parent().unwrap().join("parcel.md"),
    )
    .unwrap();
    fs::write(dir.join("parcel.md"),"# Global\n```globals\nconst flag = true;\n```\n# Another\n```vars\nconst text = 'second';\n```").unwrap();
    assert_eq!(
        execute(&describe, None, 0)["flows"][0]["label"],
        "Second parcel"
    );
    assert_eq!(
        execute(&describe, Some(&example), 0)["flows"][0]["label"],
        "Parcel check"
    );
    assert_eq!(
        execute(
            &["project", "describe", "--project", file.to_str().unwrap()],
            Some(&example),
            0
        )["flows"][0]["label"],
        "Second parcel"
    );
    let lab = execute(&["lab-parse", "--flow", "parcel"], None, 0);
    assert_eq!(
        lab["tests"][0]["inputs"],
        serde_json::json!({"flag":true,"text":"second"})
    );
    let result = execute(&["compile", "--lint-only", "--strict"], None, 1);
    assert_eq!(result["ok"], false);
    let diagnostic = &result["results"][0]["diagnostics"][0];
    assert_eq!(diagnostic["node"], "Message");
    assert_eq!(diagnostic["code"], "FC404");
    fs::write(root.join("options.json"), r#"{"skip":["parcel"]}"#).unwrap();
    for bad in [
        spec.replace("[compile]", "[compile]\nconfig='options.json'"),
        spec.replace("backend/src/generated", "../escape"),
        spec.replace("backend/src/generated", "examples/flows/out"),
        spec.replace("schema = 1", "schema = 2"),
        spec.replace("schema = 1", "runtime_crate='x'\nschema = 1"),
    ] {
        fs::write(&file, bad).unwrap();
        assert_eq!(execute(&describe, None, 1)["ok"], false);
    }
    assert!(!root.join("backend").exists());
    assert!(!dir.parent().unwrap().join("out").exists());
    fs::remove_dir_all(root).unwrap();
}
