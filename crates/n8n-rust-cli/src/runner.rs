//! Build and dispatch a runner for a verified generation.
use crate::{
    error::CliError,
    project::Project,
    publication::{self, MANIFEST, Writer, digest},
};
use n8n_rust_runtime::{
    runner::{Action, Outcome, PROTOCOL, Reply, Request, ResultBody},
    testing::{Scenario, sort_keys},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const TEMPLATE: &str = include_str!("../templates/runner_template.rs");
const TOOLCHAIN: &str = "1.100.0";
type Result<T> = std::result::Result<T, CliError>;

fn error(message: impl Into<String>) -> CliError {
    CliError::message(message)
}

struct Generation {
    digest: String,
    manifest: publication::Manifest,
    live_prompts: bool,
    compiled_snapshot: bool,
}

impl Generation {
    fn open(project: &Project) -> Result<Self> {
        Self::open_for_execution(project, false, false)
    }

    fn open_for_execution(
        project: &Project,
        live_prompts: bool,
        compiled_snapshot: bool,
    ) -> Result<Self> {
        if publication::read(project, &Writer::directory(project).join("pending.json"))?.is_some() {
            return Err(error("Generated output has an interrupted publication"));
        }
        let bytes = publication::read(project, &project.output.join(MANIFEST))?
            .ok_or_else(|| error("No generated manifest. Run compile first."))?;
        let manifest = publication::existing(project)?;
        for (name, expected) in &manifest.files {
            if name.ends_with(".rs") {
                verified(project, &project.output.join(name), expected)?;
            }
        }
        for (name, expected) in &manifest.inputs {
            let path = if let Some(name) = name.strip_prefix("workflows/")
                && !compiled_snapshot
            {
                project.workflows.join(name)
            } else if let Some(name) = name.strip_prefix("prompts/")
                && !live_prompts
            {
                project.prompts.join(name)
            } else {
                continue;
            };
            validate_relative(
                name.strip_prefix("workflows/")
                    .or_else(|| name.strip_prefix("prompts/"))
                    .expect("matched prefix"),
            )?;
            verified(project, &path, expected)?;
        }
        Ok(Self {
            digest: digest(&bytes),
            manifest,
            live_prompts,
            compiled_snapshot,
        })
    }

    fn fixture(&self, project: &Project, name: &str) -> Result<Vec<u8>> {
        let expected = self
            .manifest
            .files
            .get(name)
            .ok_or_else(|| error(format!("No generated fixture {name}")))?;
        verified(project, &project.output.join(name), expected)
    }
}

fn validate_relative(name: &str) -> Result<()> {
    if name
        .split('/')
        .any(|name| !crate::project::safe_name(name) || matches!(name, "." | ".."))
    {
        return Err(error("Invalid generation path"));
    }
    Ok(())
}

fn verified(project: &Project, path: &Path, expected: &str) -> Result<Vec<u8>> {
    let path = project.checked_path(path)?;
    let bytes = fs::read(&path).map_err(|error| {
        CliError::message(format!(
            "Cannot read generation input {}: {error}",
            path.display()
        ))
    })?;
    if digest(&bytes) != expected {
        return Err(error(format!("Generation is stale at {}", path.display())));
    }
    Ok(bytes)
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    fingerprint: String,
    executable: String,
    lock: String,
}

struct Built {
    path: PathBuf,
    fingerprint: String,
    executable_digest: String,
    reused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildPolicy {
    AllowBuild,
    ReuseOnly,
}

fn runner_not_built() -> CliError {
    error(
        "No current Rust runner. Sync and rebuild the project, or run `n8n-rust runner describe` after compiling.",
    )
}

fn development_runtime() -> Result<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../n8n-rust-runtime");
    path.canonicalize()
        .map_err(|_| error("Development runtime unavailable. Configure a project runner."))
}

fn sources(root: &Path, path: &Path, inputs: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if matches!(
            entry.file_name().to_str(),
            Some("target" | "tmp_output" | "node_modules" | ".git")
        ) {
            continue;
        }
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_symlink() {
            return Err(error("Linked runner source is unsupported"));
        }
        if kind.is_dir() {
            sources(root, &path, inputs)?;
        } else if kind.is_file()
            && (path.extension().is_some_and(|ext| ext == "rs")
                || matches!(
                    entry.file_name().to_str(),
                    Some("Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml")
                ))
        {
            inputs.insert(
                path.strip_prefix(root)
                    .expect("source root")
                    .to_string_lossy()
                    .into(),
                digest(&fs::read(path)?),
            );
        }
    }
    Ok(())
}

fn build_identity(project: &Project, generation: &Generation) -> Result<(String, Option<PathBuf>)> {
    let mut inputs = BTreeMap::new();
    let runtime = if project.runner.is_none() {
        let runtime = development_runtime()?;
        sources(&runtime, &runtime.join("src"), &mut inputs)?;
        inputs.insert(
            "runtime/Cargo.toml".into(),
            digest(&fs::read(runtime.join("Cargo.toml"))?),
        );
        let workspace = runtime
            .parent()
            .and_then(Path::parent)
            .expect("development workspace");
        for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"] {
            inputs.insert(name.into(), digest(&fs::read(workspace.join(name))?));
        }
        Some(runtime)
    } else {
        let root = cargo_path(&project.root);
        let metadata = Command::new("cargo")
            .current_dir(&root)
            .arg(format!("+{TOOLCHAIN}"))
            .args(["metadata", "--offline", "--locked", "--format-version", "1"])
            .output()?;
        if !metadata.status.success() {
            return Err(error(format!(
                "Cannot resolve project runner packages: {}",
                String::from_utf8_lossy(&metadata.stderr)
            )));
        }
        let metadata: Value = serde_json::from_slice(&metadata.stdout)?;
        inputs.insert(
            "dependency-resolution".into(),
            digest(&serde_json::to_vec(&metadata["resolve"])?),
        );
        for package in metadata["packages"]
            .as_array()
            .ok_or_else(|| error("Cargo returned no runner packages"))?
        {
            if !package["source"].is_null() {
                continue;
            }
            let manifest = package["manifest_path"]
                .as_str()
                .ok_or_else(|| error("Cargo returned no package manifest"))?;
            let manifest = Path::new(manifest);
            let dir = manifest
                .parent()
                .ok_or_else(|| error("Runner package has no directory"))?;
            let mut local = BTreeMap::new();
            sources(dir, dir, &mut local)?;
            for (file, hash) in local {
                inputs.insert(format!("{manifest:?}/{file}"), hash);
            }
        }
        inputs.insert(
            "workspace-lock".into(),
            digest(&fs::read(project.root.join("Cargo.lock"))?),
        );
        None
    };
    for name in [".cargo/config.toml", ".cargo/config"] {
        if let Some(bytes) = publication::read(project, &project.root.join(name))? {
            inputs.insert(name.into(), digest(&bytes));
        }
    }
    let flags: BTreeMap<_, _> = [
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
    ]
    .into_iter()
    .filter_map(|name| std::env::var(name).ok().map(|value| (name, value)))
    .collect();
    let fingerprint = digest(&serde_json::to_vec(&json!([
        project.root,
        project.output,
        generation.digest,
        TOOLCHAIN,
        std::env::consts::ARCH,
        std::env::consts::OS,
        project.runner,
        runtime,
        inputs,
        flags,
        digest(TEMPLATE.as_bytes()),
        env!("N8N_RUST_GENERATOR_ID"),
        "offline-locked-debug-testing"
    ]))?);
    Ok((fingerprint, runtime))
}

fn build(project: &Project, generation: &Generation, policy: BuildPolicy) -> Result<Built> {
    let (fingerprint, runtime) = build_identity(project, generation)?;
    let directory = project.root.join("tmp_output").join(&fingerprint[..24]);
    if project.checked_path(&directory)? != directory
        || directory.starts_with(&project.output)
        || project.output.starts_with(&directory)
    {
        return Err(error("Invalid runner cache directory"));
    }
    if policy == BuildPolicy::AllowBuild {
        fs::create_dir_all(&directory)?;
    }
    let lock = directory.join("build.lock");
    if project.checked_path(&lock)? != lock {
        return Err(error("Invalid runner lock"));
    }
    let lock = OpenOptions::new()
        .create(policy == BuildPolicy::AllowBuild)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock)
        .map_err(|failure| {
            if policy == BuildPolicy::ReuseOnly && failure.kind() == std::io::ErrorKind::NotFound {
                runner_not_built()
            } else {
                failure.into()
            }
        })?;
    lock.lock()?;
    let package = project
        .runner
        .as_ref()
        .map(|r| r.package.as_str())
        .unwrap_or("n8n-rust-generated-runner");
    let binary = project
        .runner
        .as_ref()
        .map(|r| r.binary.as_str())
        .unwrap_or("n8n-rust-generated-runner");
    for name in [package, binary] {
        if !crate::project::safe_name(name)
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(error("Invalid runner package or binary name"));
        }
    }
    let target = directory.join("target");
    let path = target
        .join("debug")
        .join(format!("{binary}{}", std::env::consts::EXE_SUFFIX));
    let receipt_path = directory.join("receipt.json");
    let (manifest, lockfile) = if runtime.is_some() {
        (directory.join("Cargo.toml"), directory.join("Cargo.lock"))
    } else {
        (
            project.root.join("Cargo.toml"),
            project.root.join("Cargo.lock"),
        )
    };
    if let Some(bytes) = publication::read(project, &receipt_path)?
        && let Ok(receipt) = serde_json::from_slice::<Receipt>(&bytes)
        && receipt.fingerprint == fingerprint
        && publication::read(project, &path)?
            .is_some_and(|bytes| digest(&bytes) == receipt.executable)
        && publication::read(project, &lockfile)?
            .is_some_and(|bytes| digest(&bytes) == receipt.lock)
    {
        return Ok(Built {
            path,
            fingerprint,
            executable_digest: receipt.executable,
            reused: true,
        });
    }
    if policy == BuildPolicy::ReuseOnly {
        return Err(runner_not_built());
    }
    if publication::read(project, &path)?.is_some() {
        fs::remove_file(&path)?;
    }
    if receipt_path.exists() {
        fs::remove_file(&receipt_path)?;
    }
    let log = directory.join("build.log");
    let mut command = Command::new("cargo");
    command
        .current_dir(cargo_path(&directory))
        .arg(format!("+{TOOLCHAIN}"));
    if let Some(runtime) = runtime {
        let runtime = runtime.to_string_lossy().replace('\\', "/");
        let runtime = runtime.strip_prefix("//?/").unwrap_or(&runtime);
        let runtime = serde_json::to_string(runtime)?;
        write_cache(
            project,
            &manifest,
            format!(
                r#"[workspace]
[package]
name = "n8n-rust-generated-runner"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
n8n-rust-runtime = {{ path = {runtime}, version = "=0.1.0", default-features = false, features = ["testing", "openrouter"] }}
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["macros", "rt"] }}
"#
            ),
        )?;
        let generated = project.output.join("mod.rs");
        let main = TEMPLATE.replace(
            "GENERATED_PATH",
            &format!("{:?}", generated.to_string_lossy()),
        );
        fs::create_dir_all(directory.join("src"))?;
        write_cache(project, &directory.join("src/main.rs"), main)?;
        let mut resolve = Command::new("cargo");
        resolve
            .current_dir(cargo_path(&directory))
            .arg(format!("+{TOOLCHAIN}"))
            .args(["generate-lockfile", "--offline", "--manifest-path"])
            .arg(cargo_path(&manifest));
        cargo_output(project, &mut resolve, &directory.join("resolve.log"))?;
    }
    if project.checked_path(&target)? != target {
        return Err(error("Linked runner target is unsupported"));
    }
    command
        .args(["build", "--offline", "--locked", "--manifest-path"])
        .arg(cargo_path(&manifest))
        .args(["--package", package, "--bin", binary, "--target-dir"])
        .arg(cargo_path(&target))
        .env("N8N_RUST_GENERATION", &generation.digest)
        .env("N8N_RUST_EXECUTABLE", &fingerprint)
        .env_remove("CARGO_BUILD_TARGET");
    cargo_output(project, &mut command, &log)?;
    if build_identity(project, generation)?.0 != fingerprint {
        return Err(error("Runner build inputs changed during Cargo build"));
    }
    let exe = publication::read(project, &path)?
        .ok_or_else(|| error("Cargo did not produce the configured runner"))?;
    let executable_digest = digest(&exe);
    let locked =
        publication::read(project, &lockfile)?.ok_or_else(|| error("Runner lockfile missing"))?;
    write_cache(
        project,
        &receipt_path,
        serde_json::to_vec(&Receipt {
            fingerprint: fingerprint.clone(),
            executable: executable_digest.clone(),
            lock: digest(&locked),
        })?,
    )?;
    Ok(Built {
        path,
        fingerprint,
        executable_digest,
        reused: false,
    })
}

// MSVC's linker does not consistently handle verbatim Windows paths in Cargo's arguments.
fn cargo_path(path: &Path) -> PathBuf {
    let path_text = path.to_string_lossy();
    if let Some(unc) = path_text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(drive) = path_text.strip_prefix(r"\\?\") {
        PathBuf::from(drive)
    } else {
        path.to_owned()
    }
}

fn write_cache(project: &Project, path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    if project.checked_path(path)? != path {
        return Err(error("Linked runner cache file"));
    }
    fs::write(path, bytes)?;
    Ok(())
}

fn cargo_output(project: &Project, command: &mut Command, log: &Path) -> Result<()> {
    let output = command.env_remove("OPENROUTER_API_KEY").output()?;
    let bytes = [output.stdout, output.stderr].concat();
    write_cache(project, log, &bytes)?;
    if !output.status.success() {
        return Err(error(format!(
            "Runner build failed. See {}\n{}",
            log.display(),
            String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(1024)..])
        )));
    }
    Ok(())
}

fn dispatch(
    project: &Project,
    generation: &Generation,
    built: &Built,
    action: Action,
) -> Result<ResultBody> {
    let latest = Generation::open_for_execution(
        project,
        generation.live_prompts,
        generation.compiled_snapshot,
    )?;
    if latest.digest != generation.digest
        || build_identity(project, &latest)?.0 != built.fingerprint
    {
        return Err(error("Generated output changed before runner dispatch"));
    }
    verified(project, &built.path, &built.executable_digest)?;
    let mut child = Command::new(&built.path);
    child
        .env_remove("OPENROUTER_API_KEY")
        .env_remove("N8N_RUST_RUNNER_OPENROUTER_KEY")
        .env_remove("N8N_RUST_RUNNER_OPENROUTER_BASE");
    if matches!(action, Action::ExecuteLive { .. }) {
        let key = project
            .lab_execution
            .api_key()
            .ok_or_else(|| error("Configure OPENROUTER_API_KEY for live Rust labs"))?;
        child.env("N8N_RUST_RUNNER_OPENROUTER_KEY", key).env(
            "N8N_RUST_RUNNER_OPENROUTER_BASE",
            project.lab_execution.provider_base()?,
        );
    }
    let mut child = child
        .current_dir(&project.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let request_id = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let payload = serde_json::to_vec(&Request {
        protocol: PROTOCOL,
        request_id: request_id.clone(),
        generation: generation.digest.clone(),
        executable: built.fingerprint.clone(),
        action,
    })?;
    let mut input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    let diagnostics = child.stderr.take().expect("piped stderr");
    let bytes = thread::scope(|scope| -> Result<Vec<u8>> {
        let sent = scope.spawn(move || input.write_all(&payload));
        let out = scope.spawn(move || crate::recorder::read_bounded(output));
        let err = scope.spawn(move || crate::recorder::read_bounded(diagnostics));
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if start.elapsed() < Duration::from_secs(60) => {
                    thread::sleep(Duration::from_millis(25))
                }
                result => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(error(if let Err(e) = result {
                        e.to_string()
                    } else {
                        "Runner timed out".into()
                    }));
                }
            }
        };
        let (bytes, overflow) = out.join().expect("stdout thread")?;
        let (diagnostics, _) = err.join().expect("stderr thread")?;
        if !status?.success() {
            return Err(error(format!(
                "Runner failed: {}",
                String::from_utf8_lossy(&diagnostics[..diagnostics.len().min(2048)])
            )));
        }
        sent.join().expect("stdin thread")?;
        if overflow {
            return Err(error("Runner output exceeded 8 MiB"));
        }
        Ok(bytes)
    })?;
    let reply: Reply = serde_json::from_slice(&bytes)?;
    if reply.protocol != PROTOCOL
        || reply.request_id != request_id
        || reply.generation != generation.digest
        || reply.executable != built.fingerprint
    {
        return Err(error(
            "Runner returned an unexpected protocol or build identity",
        ));
    }
    if let ResultBody::Rejected { message } = reply.body {
        return Err(error(message));
    }
    Ok(reply.body)
}

pub fn describe(project: &Project) -> Result<Value> {
    let _lock = Writer::read_lock(project)?;
    let generation = Generation::open(project)?;
    let built = build(project, &generation, BuildPolicy::AllowBuild)?;
    let ResultBody::Metadata { flows } = dispatch(project, &generation, &built, Action::Metadata)?
    else {
        return Err(error("Unexpected runner metadata reply"));
    };
    Ok(
        json!({"ok":true,"protocol":PROTOCOL,"generation":generation.digest,"build":built.fingerprint,"reused":built.reused,"flows":flows}),
    )
}

pub fn replay(project: &Project, slug: &str, case: &str, trace: bool) -> Result<Value> {
    if !project
        .flows
        .iter()
        .any(|flow| flow.slug == slug && flow.compile && flow.record())
    {
        return Err(error(format!("Flow {slug} has no compiled replay")));
    }
    validate_relative(case)?;
    if case.contains('/') {
        return Err(error("Expected one case ID"));
    }
    let _lock = Writer::read_lock(project)?;
    let generation = Generation::open(project)?;
    let scenario: Scenario = serde_json::from_slice(&generation.fixture(
        project,
        &format!("conformance/scenarios/{slug}/{case}.scenario.json"),
    )?)?;
    let recording: Value = serde_json::from_slice(&generation.fixture(
        project,
        &format!("conformance/recordings/{slug}/{case}.recording.json"),
    )?)?;
    let key = format!("workflows/{slug}.n8n.json");
    if generation.manifest.inputs.get(&key).map(String::as_str) != recording["flowSha256"].as_str()
    {
        return Err(error(
            "Recording workflow digest does not match the generation",
        ));
    }
    let built = build(project, &generation, BuildPolicy::AllowBuild)?;
    let action = Action::Replay {
        slug: slug.into(),
        input: scenario.inputs,
        responses: scenario.responses,
        trace,
    };
    let ResultBody::Executed {
        outcome,
        requests,
        script_error,
        trace,
        events,
    } = dispatch(project, &generation, &built, action)?
    else {
        return Err(error("Unexpected replay reply"));
    };
    let actual = match outcome {
        Outcome::Output { value } => json!({"output":value}),
        Outcome::Failure { node, .. } => json!({"error":{"node":node}}),
    };
    let requests = serde_json::to_value(requests)?;
    let mut differences = Vec::new();
    if sort_keys(&actual) != sort_keys(&recording["result"]) {
        differences.push(json!({"path":"/result","expected":recording["result"],"actual":actual}));
    }
    if sort_keys(&requests) != sort_keys(&recording["requests"]) {
        differences
            .push(json!({"path":"/requests","expected":recording["requests"],"actual":requests}));
    }
    if let Some(script_error) = script_error {
        differences.push(json!({"path":"/responses","error":script_error}));
    }
    Ok(
        json!({"ok":differences.is_empty(),"status":if differences.is_empty(){"match"}else{"difference"},
        "protocol":PROTOCOL,"flow":slug,"case":case,"generation":generation.digest,"build":built.fingerprint,
        "reused":built.reused,"result":actual,"requests":requests,"differences":differences,"trace":trace,"events":events}),
    )
}

pub(crate) struct Session<'a> {
    project: &'a Project,
    _lock: Option<fs::File>,
    generation: Generation,
    built: Built,
    build_ms: u64,
}

impl<'a> Session<'a> {
    pub(crate) fn prepare(
        project: &'a Project,
        live_prompts: bool,
        compiled_snapshot: bool,
    ) -> Result<Self> {
        let lock = Writer::read_lock(project)?;
        let generation = Generation::open_for_execution(project, live_prompts, compiled_snapshot)?;
        let start = Instant::now();
        let policy = if live_prompts {
            BuildPolicy::ReuseOnly
        } else {
            BuildPolicy::AllowBuild
        };
        let built = build(project, &generation, policy)?;
        Ok(Self {
            project,
            _lock: lock,
            generation,
            built,
            build_ms: crate::engine::millis(start),
        })
    }

    pub(crate) fn manifest(&self) -> &publication::Manifest {
        &self.generation.manifest
    }

    pub(crate) fn validate(&self, slug: &str, input: Value) -> Result<Value> {
        match dispatch(
            self.project,
            &self.generation,
            &self.built,
            Action::Validate {
                slug: slug.into(),
                input,
            },
        )? {
            ResultBody::Valid { input } => Ok(input),
            _ => Err(error("Unexpected validation response")),
        }
    }

    pub(crate) fn execute(
        &self,
        slug: &str,
        input: Value,
        scenario: Option<Scenario>,
        trace: bool,
    ) -> Value {
        let start = Instant::now();
        let action = if let Some(scenario) = scenario {
            Action::Replay {
                slug: slug.into(),
                input,
                responses: scenario.responses,
                trace,
            }
        } else if self.generation.live_prompts && self.project.lab_execution.api_key().is_some() {
            Action::ExecuteLive {
                slug: slug.into(),
                input,
                prompt_root: self.project.prompts.clone(),
                trace,
            }
        } else {
            Action::Execute {
                slug: slug.into(),
                input,
                prompt_root: self
                    .generation
                    .live_prompts
                    .then(|| self.project.prompts.clone()),
                trace,
            }
        };
        let mut result =
            json!({"status":"incomplete","trace":{"available":false,"reason":"No runner trace"}});
        match dispatch(self.project, &self.generation, &self.built, action) {
            Ok(ResultBody::Executed {
                outcome,
                script_error,
                trace: nodes,
                events,
                ..
            }) => {
                if trace {
                    result["trace"] = json!({"available":true,"nodes":nodes,"events":events});
                }
                match outcome {
                    Outcome::Output { value } => {
                        result["status"] = "success".into();
                        result["output"] = value;
                    }
                    Outcome::Failure { node, message, .. } if !node.is_empty() => {
                        result["status"] = "failure".into();
                        result["error"] = json!({"node":node,"message":message});
                    }
                    Outcome::Failure { message, .. } => result["error"] = message.into(),
                }
                if let Some(error) = script_error {
                    result["status"] = "incomplete".into();
                    result["scriptError"] = error.into();
                }
            }
            Ok(_) => result["error"] = "Unexpected response from runner".into(),
            Err(error) => result["error"] = error.to_string().into(),
        }
        result["executionMs"] = crate::engine::millis(start).into();
        result["buildMs"] = self.build_ms.into();
        result["reused"] = self.built.reused.into();
        result["generation"] = self.generation.digest.clone().into();
        result
    }
}

pub(crate) fn scenario(project: &Project, slug: &str, case: &str) -> Result<Scenario> {
    validate_relative(case)?;
    if case.contains('/') {
        return Err(error("Expected one case ID"));
    }
    let _lock = Writer::read_lock(project)?;
    let manifest = publication::existing(project)?;
    let name = format!("conformance/scenarios/{slug}/{case}.scenario.json");
    let hash = manifest
        .files
        .get(&name)
        .ok_or_else(|| error(format!("Unknown scenario {case}")))?;
    Ok(serde_json::from_slice(&verified(
        project,
        &project.output.join(name),
        hash,
    )?)?)
}
