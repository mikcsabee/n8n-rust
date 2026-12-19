use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Project {
    root: PathBuf,
}
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "generation test {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let project = Self { root };
        for name in [
            "parcel.n8n.json",
            "parcel.md",
            "routing.n8n.json",
            "survey.n8n.json",
            "lab/parcel.md",
        ] {
            project.set(
                &format!("examples/flows/{name}"),
                fs::read(Path::new("../../examples/flows").join(name)).unwrap(),
            );
        }
        for (flow, cases) in [
            ("parcel", &["default", "lab", "override"][..]),
            ("routing", &["express", "standard"]),
            ("survey", &["success", "failure"]),
        ] {
            for case in cases {
                let name = format!("examples/conformance/cases/{flow}/{case}.case.json");
                project.set(&name, fs::read(Path::new("../..").join(&name)).unwrap());
            }
        }
        project.set(
            "project.toml",
            include_str!("../../../n8n-rust.example.toml")
                .replace("examples/generated", "backend/src/generated"),
        );
        project.set("fixture.cjs",r#"
const fs=require('node:fs');
const {createHash}=require('node:crypto');
const req=JSON.parse(fs.readFileSync(0,'utf8'));
if (process.env.TEST_CRASH === '1') process.exit(9);
if (process.env.TEST_EDIT) fs.appendFileSync(process.env.TEST_EDIT,' ');
const path=require('node:path');
const prompt=path.join(req.prompts,'parcel.md');
const output={inputs:req.scenario.inputs,prompt:fs.existsSync(prompt)?fs.readFileSync(prompt,'utf8'):null,scripts:req.scenario.responses};
process.stdout.write(JSON.stringify({
 flowSha256:createHash('sha256').update(fs.readFileSync(req.source)).digest('hex'),
 requests:req.scenario.responses.map(s=>({path:s.path})),
 result:req.expectedFailureNode?{error:{node:req.expectedFailureNode}}:{output}
})+'\n');
"#);
        project
    }
    fn set(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn output(&self) -> PathBuf {
        self.root.join("backend/src/generated")
    }
    fn run(&self, args: &[&str], env: &[(&str, &str)], code: i32) -> Value {
        let mut command = Command::new(env!("CARGO_BIN_EXE_n8n-rust"));
        let output = command
            .current_dir(&self.root)
            .args([
                "compile",
                "--project",
                "project.toml",
                "--recorder",
                "fixture.cjs",
                "--json",
            ])
            .args(args)
            .envs(env.iter().copied())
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
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, result: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    walk(root, &entry.path(), result);
                } else {
                    result.insert(
                        entry.path().strip_prefix(root).unwrap().to_owned(),
                        fs::read(entry.path()).unwrap(),
                    );
                }
            }
        }
        let root = self.output();
        let mut files = BTreeMap::new();
        walk(&root, &root, &mut files);
        files
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn generation_and_read_only_drift_at_alternate_target() {
    let project = Project::new();
    assert_eq!(project.run(&[], &[], 0)["caseCount"], 7);
    let initial = project.files();
    let sibling = Project::new();
    sibling.run(&[], &[], 0);
    assert_eq!(initial, sibling.files());
    assert_eq!(
        project.run(&[], &[("TEST_CRASH", "1")], 0)["changedPaths"],
        serde_json::json!([])
    );
    project.run(&["--check"], &[], 0);

    let prompt = "examples/flows/parcel.md";
    let original = fs::read_to_string(project.root.join(prompt)).unwrap();
    project.set(prompt, format!("{original}\nAdditional paragraph.\n"));
    let stale = project.run(&["--check"], &[], 1);
    assert!(
        stale["stale"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "conformance/recordings/parcel/default.recording.json")
    );
    assert_eq!(project.files(), initial);
    project.run(&[], &[], 0);
    let after_prompt = project.files();
    project.set(
        "examples/conformance/cases/survey/success.case.json",
        r#"{"inputs":{},"responses":[{"path":"/api/alpha/decisions","body":{"changed":true}}]}"#,
    );
    let stale = project.run(&["--check"], &[], 1);
    assert!(
        stale["stale"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "conformance/scenarios/survey/success.scenario.json")
    );
    assert_eq!(project.files(), after_prompt);
    project.run(&[], &[], 0);
    let good = project.files();

    let removed = "conformance/recordings/parcel/default.recording.json";
    fs::remove_file(project.output().join(removed)).unwrap();
    let stale = project.run(&["--check"], &[], 1);
    assert!(
        stale["stale"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == removed)
    );
    project.run(&[], &[], 0);
    assert_eq!(project.files(), good);
    let edited = project.output().join("parcel.rs");
    fs::write(&edited, b"edited").unwrap();
    project.run(&["--check"], &[], 1);
    assert_eq!(fs::read(&edited).unwrap(), b"edited");
    project.run(&[], &[], 0);
    let orphan = project
        .output()
        .join("conformance/recordings/parcel/orphan.recording.json");
    fs::write(&orphan, b"{}").unwrap();
    let stale = project.run(&["--check"], &[], 1);
    assert!(
        stale["stale"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "conformance/recordings/parcel/orphan.recording.json")
    );
    assert!(orphan.is_file());
    fs::remove_file(orphan).unwrap();

    let spec = include_str!("../../../n8n-rust.example.toml")
        .replace("examples/generated", "backend/src/generated")
        .split("[[flows]]")
        .take(2)
        .collect::<Vec<_>>()
        .join("[[flows]]")
        .replace("compile = true", "compile = false\nconformance = true");
    project.set("project.toml", spec);
    assert_eq!(project.run(&[], &[], 0)["caseCount"], 3);
    assert!(!project.output().join("parcel.rs").exists());
    assert!(!project.output().join("survey.rs").exists());
    assert!(
        !project
            .output()
            .join("conformance/recordings/survey/success.recording.json")
            .exists()
    );
    assert!(
        project
            .output()
            .join("conformance/recordings/parcel/default.recording.json")
            .exists()
    );
    project.run(&["--check"], &[], 0);
}

#[test]
fn failed_diagnostics_recording_conflict_and_concurrent_edit_preserve_output() {
    let project = Project::new();
    project.set("backend/src/generated/keep.txt", "unrelated");
    project.run(&[], &[], 0);
    let initial = project.files();
    let survey = "examples/flows/survey.n8n.json";
    let source = fs::read_to_string(project.root.join(survey)).unwrap();
    project.set(
        survey,
        source.replace("\"typeVersion\": 1", "\"typeVersion\": 2"),
    );
    assert_eq!(project.run(&[], &[], 1)["results"][2]["status"], "failed");
    assert_eq!(project.files(), initial);
    project.set(survey, source);
    let parcel = "examples/flows/parcel.n8n.json";
    let source = fs::read_to_string(project.root.join(parcel)).unwrap();
    project.set(parcel, source.replace(".json.text", ".json.unknown"));
    let strict = project.run(&["--strict"], &[("TEST_CRASH", "1")], 1);
    assert_eq!(strict["diagnostics"][0]["code"], "FC404");
    assert_eq!(strict["diagnostics"][0]["node"], "Message");
    assert_eq!(project.files(), initial);
    project.set(parcel, source);
    let prompt = project.root.join("examples/flows/parcel.md");
    let old = fs::read_to_string(&prompt).unwrap();
    fs::write(&prompt, format!("{old}\n")).unwrap();
    let crash = project.run(&[], &[("TEST_CRASH", "1")], 1);
    assert!(crash["error"].as_str().unwrap().contains("Recorder failed"));
    assert_eq!(project.files(), initial);
    let conflict = project.run(&[], &[("TEST_EDIT", prompt.to_str().unwrap())], 1);
    assert!(
        conflict["error"]
            .as_str()
            .unwrap()
            .contains("Inputs changed")
    );
    assert_eq!(project.files(), initial);
}

#[test]
fn interrupted_publication_is_recovered_before_concurrent_writes() {
    let project = Project::new();
    project.run(&[], &[], 0);
    let initial = project.files();
    let work = project.root.join("tmp_output");
    let journal = fs::read_dir(work)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("pending.json");
    fs::write(
        &journal,
        serde_json::to_vec(&serde_json::json!({"parcel.rs":initial[&PathBuf::from("parcel.rs")]}))
            .unwrap(),
    )
    .unwrap();
    fs::write(project.output().join("parcel.rs"), "partially installed").unwrap();
    let check = project.run(&["--check"], &[], 1);
    assert!(check["error"].as_str().unwrap().contains("interrupted"));
    assert!(journal.exists());
    std::thread::scope(|scope| {
        let first = scope.spawn(|| project.run(&[], &[("TEST_CRASH", "1")], 0));
        let second = scope.spawn(|| project.run(&[], &[("TEST_CRASH", "1")], 0));
        first.join().unwrap();
        second.join().unwrap();
    });
    assert_eq!(project.files(), initial);
    assert!(!journal.exists());
}

#[cfg(windows)]
#[test]
fn failed_rename_restores_previously_installed_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let project = Project::new();
    project.set("backend/src/generated/keep.txt", "unrelated");
    project.run(&[], &[], 0);
    let initial = project.files();
    let parcel = "examples/flows/parcel.n8n.json";
    let source = fs::read_to_string(project.root.join(parcel)).unwrap();
    project.set(parcel, format!("{source}\n"));
    let hold = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(project.output().join("parcel.rs"))
        .unwrap();
    let result = project.run(&[], &[], 1);
    assert!(
        !result["error"]
            .as_str()
            .unwrap()
            .contains("rollback pending"),
        "{result}"
    );
    drop(hold);
    assert_eq!(project.files(), initial);
    project.run(&[], &[], 0);
    assert_ne!(project.files(), initial);
}
