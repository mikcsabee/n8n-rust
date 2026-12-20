use n8n_rust_cli::project::Project;
use std::{fs, process::Command};

#[test]
fn shared_project_fixtures() {
    let root = std::env::temp_dir().join(format!("project-fixtures-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let flows = root.join("flows");
    fs::create_dir(&flows).unwrap();
    fs::copy(
        "../../examples/flows/parcel.n8n.json",
        flows.join("parcel.n8n.json"),
    )
    .unwrap();
    let file = root.join("project.toml");
    for name in ["valid", "duplicate", "sync", "escape"] {
        fs::copy(
            format!("../../examples/project-fixtures/{name}.toml"),
            &file,
        )
        .unwrap();
        let result = Project::load(Some(file.clone()));
        assert_eq!(result.is_ok(), name == "valid", "{name}");
    }
    let spec = include_str!("../../../examples/project-fixtures/valid.toml");
    let outside = root.join("outside");
    let inside = root.join("inside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(&inside).unwrap();
    let sibling_config = inside.join("project.toml");
    fs::write(
        &sibling_config,
        spec.replace("project_root=\".\"", "project_root=\"..\""),
    )
    .unwrap();
    assert_eq!(
        Project::load(Some(sibling_config)).unwrap().root,
        root.canonicalize().unwrap()
    );
    let link = inside.join("generated");
    #[cfg(windows)]
    assert!(Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_TARGET -ErrorAction Stop | Out-Null"]).env("TEST_LINK",&link).env("TEST_TARGET",&outside).status().unwrap().success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    fs::create_dir(inside.join("flows")).unwrap();
    fs::copy(
        flows.join("parcel.n8n.json"),
        inside.join("flows/parcel.n8n.json"),
    )
    .unwrap();
    fs::write(
        &file,
        spec.replace("project_root=\".\"", "project_root=\"inside\"")
            .replace("output=\"generated\"", "output=\"generated/subdir\""),
    )
    .unwrap();
    let error = Project::load(Some(file)).err().unwrap();
    assert!(error.to_string().contains("Unsafe project path"));
    assert!(!outside.join("subdir").exists());
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_discovery() {
    let output = Command::new(env!("CARGO_BIN_EXE_n8n-rust"))
        .current_dir("../../apps/n8n-rust-ui")
        .env("N8N_RUST_PROJECT", "missing.toml")
        .args([
            "compile",
            "--discover",
            "../../examples/flows",
            "--lint-only",
            "--strict",
            "--json",
        ])
        .output()
        .unwrap();
    let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{data}");
    assert_eq!(data["results"].as_array().unwrap().len(), 3);
    assert_eq!(data["contracts"]["routing"]["defaults"]["express"], true);
    assert_eq!(data["dependencies"].as_object().unwrap().len(), 4);
}
