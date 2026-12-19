use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Fixture {
    fn create() -> Self {
        let root = std::env::temp_dir().join(format!("runner tests {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let this = Self(root);
        for name in [
            "parcel.n8n.json",
            "survey.n8n.json",
            "parcel.md",
            "lab/parcel.md",
        ] {
            this.write(
                &format!("examples/flows/{name}"),
                fs::read(Path::new("../../examples/flows").join(name)).unwrap(),
            );
        }
        for (flow, id) in [
            ("parcel", "default"),
            ("survey", "success"),
            ("survey", "failure"),
        ] {
            let path = format!("examples/conformance/cases/{flow}/{id}.case.json");
            this.write(&path, fs::read(Path::new("../..").join(&path)).unwrap());
        }
        let config = include_str!("../../../n8n-rust.example.toml").replace(
            "[[flows]]\nslug = \"routing\"\nlabel = \"Parcel routing\"\ncompile = true\n\n",
            "",
        );
        this.write("project.toml", config);
        this
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn cli(&self, args: &[&str], options: &[(&str, &str)], code: i32) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_n8n-rust"))
            .current_dir(&self.0)
            .args(["--project", "project.toml", "--json"])
            .args(args)
            .envs(options.iter().copied())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn replay(&self, slug: &str, id: &str, options: &[(&str, &str)], code: i32) -> Value {
        self.cli(
            &["replay", "--flow", slug, "--scenario", id, "--trace"],
            options,
            code,
        )
    }

    fn runner_dir(&self, result: &Value) -> PathBuf {
        self.0
            .join("tmp_output")
            .join(&result["build"].as_str().unwrap()[..24])
    }

    fn configure_runner(&self) {
        let cfg = fs::read_to_string(self.0.join("project.toml")).unwrap();
        self.write(
            "project.toml",
            format!("{cfg}\n[runner]\npackage='project-runner'\nbinary='project-runner'\n"),
        );
        let runtime = Path::new("../n8n-rust-runtime").canonicalize().unwrap();
        let runtime = runtime.to_string_lossy().replace('\\', "/");
        let runtime = runtime.strip_prefix("//?/").unwrap_or(&runtime);
        self.write(
            "Cargo.toml",
            format!(
                r#"[workspace]
[package]
name = "project-runner"
version = "0.0.0"
edition = "2024"
publish = false
[dependencies]
n8n-rust-runtime = {{ path = {runtime:?}, default-features = false, features = ["testing"] }}
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["macros","rt"] }}
"#
            ),
        );
        let source = include_str!("../templates/runner_template.rs")
            .replace("GENERATED_PATH", "\"../examples/generated/mod.rs\"")
            .replace(
                "        generated::run_json(slug, input, env).await",
                r#"
        let mut input = input;
        if slug == "survey" && std::env::var("TEST_MUTATION").as_deref() == Ok("request") {
            input["state"]["delivered"] = false.into();
        }
        let mut output = generated::run_json(slug, input, env).await?;
        if slug == "parcel" && std::env::var("TEST_MUTATION").as_deref() == Ok("result") {
            output["output"] = false.into();
        }
        Ok(output)"#,
            );
        self.write("src/main.rs", source);
        assert!(
            Command::new(env!("CARGO"))
                .current_dir(&self.0)
                .args(["generate-lockfile", "--offline"])
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
#[ignore = "builds isolated runners offline and requires the built local recorder to prepare fixtures"]
fn cold_cached_configured_and_differing_replays() {
    let fixture = Fixture::create();
    let recorder = Path::new("../../tools/conformance/dist/record.js")
        .canonicalize()
        .unwrap();
    fixture.cli(
        &[
            "compile",
            "--strict",
            "--recorder",
            recorder.to_str().unwrap(),
        ],
        &[],
        0,
    );
    let output = fixture.0.join("examples/generated");
    let file = output.join("conformance/recordings/survey/failure.recording.json");
    let previous = fs::read(&file).unwrap();

    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| fixture.replay("survey", "success", &[], 0));
        let b = scope.spawn(|| fixture.replay("parcel", "default", &[], 0));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(a["build"], b["build"]);
    assert_ne!(a["reused"], b["reused"]);
    assert_eq!(a["requests"].as_array().unwrap().len(), 1);
    assert_eq!(b["trace"].as_array().unwrap().last().unwrap(), "Check");
    let fail = fixture.replay("survey", "failure", &[("PATH", "")], 0);
    assert_eq!(fail["reused"], true);
    assert_eq!(fail["result"]["error"]["node"], "Assess");
    let success_without_node = fixture.replay("survey", "success", &[("PATH", "")], 0);
    assert_eq!(success_without_node["reused"], true);
    let description = fixture.cli(&["runner", "describe"], &[], 0);
    assert_eq!(description["protocol"], 1);
    assert_eq!(description["flows"].as_array().unwrap().len(), 2);

    let directory = fixture.runner_dir(&a);
    let original_binary = directory.join("target/debug").join(format!(
        "n8n-rust-generated-runner{}",
        std::env::consts::EXE_SUFFIX
    ));
    let binary = fs::read(original_binary).unwrap();
    fs::remove_dir_all(&directory).unwrap();
    let rebuilt = fixture.replay("parcel", "default", &[], 0);
    assert_eq!(rebuilt["reused"], false);
    assert_eq!(rebuilt["build"], a["build"]);

    fixture.configure_runner();
    let custom = fixture.replay("survey", "failure", &[], 0);
    assert_eq!(custom["reused"], false);
    assert_ne!(custom["build"], a["build"]);
    let difference = fixture.replay("survey", "success", &[("TEST_MUTATION", "request")], 1);
    assert_eq!(difference["differences"][0]["path"], "/requests");
    let difference = fixture.replay("parcel", "default", &[("TEST_MUTATION", "result")], 1);
    assert_eq!(difference["differences"][0]["path"], "/result");
    assert_eq!(fs::read(&file).unwrap(), previous);

    let runner = fixture.runner_dir(&custom);
    let executable = runner
        .join("target/debug")
        .join(format!("project-runner{}", std::env::consts::EXE_SUFFIX));
    fs::write(&executable, &binary).unwrap();
    let receipt = runner.join("receipt.json");
    let mut receipt_data: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    let hash: String = Sha256::digest(&binary)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    receipt_data["executable"] = json!(hash);
    fs::write(receipt, serde_json::to_vec(&receipt_data).unwrap()).unwrap();
    assert!(
        fixture.replay("parcel", "default", &[], 2)["error"]
            .as_str()
            .unwrap()
            .contains("identity")
    );

    let spec = fs::read_to_string(fixture.0.join("project.toml")).unwrap();
    fixture.write(
        "project.toml",
        spec.replace("binary='project-runner'", "binary='missing-runner'"),
    );
    assert!(
        fixture.replay("parcel", "default", &[], 2)["error"]
            .as_str()
            .unwrap()
            .contains("Runner build failed")
    );
    fixture.write("project.toml", spec);

    let prompt = fixture.0.join("examples/flows/parcel.md");
    let original = fs::read_to_string(&prompt).unwrap();
    fs::write(prompt, format!("{original}\nchanged\n")).unwrap();
    assert!(
        fixture.replay("parcel", "default", &[], 2)["error"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
}
