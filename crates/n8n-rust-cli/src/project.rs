use crate::{
    error::CliError,
    lab::{markdown::process_lab, vars::compiled_test_variables},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Component, Path, PathBuf},
};

type Result<T> = std::result::Result<T, CliError>;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: u32,
    project_root: PathBuf,
    workflows: PathBuf,
    prompts: PathBuf,
    labs: PathBuf,
    compile: Compile,
    conformance: Conformance,
    flows: Vec<Flow>,
    #[serde(default)]
    n8n: Connection,
    #[serde(default)]
    lab_execution: LabExecution,
    runner: Option<RunnerConfig>,
}
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct LabExecution {
    pub hosted_local_prompts: bool,
    pub hosted_judge_flow: Option<String>,
    pub judge_model: Option<String>,
    pub openrouter_api_key: Option<String>,
    pub openrouter_base_url: Option<String>,
}

impl LabExecution {
    pub(crate) fn api_key(&self) -> Option<String> {
        env::var("OPENROUTER_API_KEY")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| self.openrouter_api_key.clone())
            .and_then(|value| (!value.trim().is_empty()).then(|| value.trim().to_owned()))
    }

    pub(crate) fn provider_base(&self) -> Result<&str> {
        let value = self
            .openrouter_base_url
            .as_deref()
            .unwrap_or(n8n_rust_runtime::llm::OPENROUTER_API_BASE);
        let url = reqwest::Url::parse(value)
            .map_err(|_| CliError::message("Invalid lab provider URL"))?;
        if !(url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)))
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(CliError::message(
                "Lab provider URL must use HTTPS or loopback HTTP",
            ));
        }
        Ok(value)
    }
}

pub(crate) fn is_loopback(url: &reqwest::Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|addr| addr.is_loopback())
    })
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Compile {
    output: PathBuf,
    config: Option<PathBuf>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Conformance {
    cases: PathBuf,
}
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    host: Option<String>,
    api_key: Option<String>,
    timeout_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Clone)]
pub struct Flow {
    pub slug: String,
    pub label: String,
    pub compile: bool,
    #[serde(default)]
    pub lab: bool,
    pub conformance: Option<bool>,
    pub sync_id: Option<String>,
    pub webhook: Option<String>,
    pub webhook_response: Option<crate::engine::ResponseShape>,
    pub input_contract: Option<PathBuf>,
    pub hosted_prompt_prefix: Option<String>,
    #[serde(default)]
    pub compare_ignore: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunnerConfig {
    pub package: String,
    pub binary: String,
}

impl Flow {
    pub fn record(&self) -> bool {
        self.conformance.unwrap_or(self.compile)
    }
}

#[derive(Clone)]
pub struct Project {
    pub(crate) runner: Option<RunnerConfig>,
    pub(crate) source: PathBuf,
    pub(crate) config_source: Option<PathBuf>,
    pub root: PathBuf,
    pub workflows: PathBuf,
    pub prompts: PathBuf,
    pub labs: PathBuf,
    pub cases: PathBuf,
    pub output: PathBuf,
    pub flows: Vec<Flow>,
    pub config: n8n_rust_compiler::Config,
    pub(crate) lab_execution: LabExecution,
    connection: Connection,
}

fn locate(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit.or_else(|| {
        env::var_os("N8N_RUST_PROJECT")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    }) {
        return Ok(path);
    }
    env::current_dir()?
        .ancestors()
        .map(|d| d.join("n8n-rust.toml"))
        .find(|p| p.is_file())
        .ok_or_else(|| CliError::message("Cannot find n8n-rust.toml. Specify --project."))
}

pub(crate) fn safe_name(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").to_ascii_lowercase();
    !s.is_empty()
        && !s.ends_with(['.', ' '])
        && !s.contains([':', '<', '>', '"', '|', '?', '*', '\\', '/'])
        && !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        && !(stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}

/// Resolve each existing component, including links, before appending a new suffix.
fn resolve(root: &Path, path: &Path) -> Result<PathBuf> {
    let invalid = || CliError::message(format!("Unsafe project path {}", path.display()));
    if path.as_os_str().is_empty() {
        return Err(invalid());
    }
    let mut current = root.to_owned();
    for part in path.components() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) if name.to_str().is_some_and(safe_name) => current.push(name),
            _ => return Err(invalid()),
        }
        match current.symlink_metadata() {
            Ok(_) => {
                current = current.canonicalize().map_err(|_| invalid())?;
                if !current.starts_with(root) {
                    return Err(invalid());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(current)
}
fn overlap(a: &Path, b: &Path) -> bool {
    let a = PathBuf::from(a.to_string_lossy().to_lowercase());
    let b = PathBuf::from(b.to_string_lossy().to_lowercase());
    a.starts_with(&b) || b.starts_with(&a)
}
impl Project {
    pub(crate) fn checked_path(&self, path: &Path) -> Result<PathBuf> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| CliError::message("Path outside selected project"))?;
        resolve(&self.root, relative)
    }
    pub fn load(explicit: Option<PathBuf>) -> Result<Self> {
        Self::load_config(explicit, true)
    }

    /// Browsing the catalog and using compiled snapshots do not require exports.
    pub fn load_catalog(explicit: Option<PathBuf>) -> Result<Self> {
        Self::load_config(explicit, false)
    }

    fn load_config(explicit: Option<PathBuf>, require_exports: bool) -> Result<Self> {
        let file = locate(explicit)?.canonicalize()?;
        let data = fs::read_to_string(&file)?;
        let spec: File = toml::from_str(&data).map_err(|e: toml::de::Error| {
            CliError::message(format!(
                "Invalid project TOML near byte {}",
                e.span().map_or(0, |s| s.start)
            ))
        })?;
        if spec.schema != 1 {
            return Err(CliError::message("Expected project schema 1"));
        }
        // The configuration selects the trust boundary. Paths within the
        // selected project are resolved separately and must stay inside it.
        let root = file
            .parent()
            .unwrap()
            .join(&spec.project_root)
            .canonicalize()?;
        if !root.is_dir() {
            return Err(CliError::message(
                "project_root must be an existing directory",
            ));
        }
        let workflows = resolve(&root, &spec.workflows)?;
        let prompts = resolve(&root, &spec.prompts)?;
        let labs = resolve(&root, &spec.labs)?;
        let cases = resolve(&root, &spec.conformance.cases)?;
        let output = resolve(&root, &spec.compile.output)?;
        if output.exists() && !output.is_dir()
            || [&workflows, &prompts, &labs, &cases, &file]
                .iter()
                .any(|p| overlap(p, &output))
        {
            return Err(CliError::message(
                "Invalid compile.output or overlap with project inputs",
            ));
        }
        for dir in [&output, &workflows, &prompts, &labs, &cases] {
            if dir
                .ancestors()
                .find(|p| p.exists())
                .is_none_or(|p| !p.is_dir())
            {
                return Err(CliError::message(format!(
                    "Expected directory at {}",
                    dir.display()
                )));
            }
        }
        let mut config = n8n_rust_compiler::Config::default();
        let mut config_source = None;
        if let Some(path) = spec.compile.config {
            let path = resolve(&root, &path)?;
            if overlap(&path, &output) {
                return Err(CliError::message("Compiler config overlaps output"));
            }
            config = serde_json::from_slice(&fs::read(&path)?)?;
            config_source = Some(path);
        }
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        if spec.flows.is_empty() {
            return Err(CliError::message("Empty flow catalog"));
        }
        for f in &spec.flows {
            let s = &f.slug;
            let module = n8n_rust_compiler::emit::identifiers::module_name(s)?;
            if f.label.trim().is_empty()
                || f.webhook.as_deref().is_some_and(|s| s.trim().is_empty())
            {
                return Err(CliError::message(format!("Empty label or webhook for {s}")));
            }
            if !names.insert(module) {
                return Err(CliError::message(format!("Ambiguous workflow slug {s}")));
            }
            if let Some(id) = &f.sync_id
                && (id.trim().is_empty() || !ids.insert(id))
            {
                return Err(CliError::message(format!(
                    "Invalid or duplicate sync ID for {s}"
                )));
            }
            if f.compile && config.skip.contains(s) {
                return Err(CliError::message(format!(
                    "{s} conflicts with compiler skip"
                )));
            }
            if !f.compile && !config.skip.contains(s) {
                config.skip.push(s.clone())
            }
            for (enabled, dir, suffix) in [
                (
                    require_exports && (f.compile || f.record() || f.lab),
                    &workflows,
                    "n8n.json",
                ),
                (f.lab, &labs, "md"),
            ] {
                if enabled && !resolve(dir, Path::new(&format!("{s}.{suffix}")))?.is_file() {
                    return Err(CliError::message(format!("Missing {s}.{suffix}")));
                }
            }
        }
        Ok(Self {
            source: file,
            config_source,
            root,
            workflows,
            prompts,
            labs,
            cases,
            output,
            flows: spec.flows,
            config,
            connection: spec.n8n,
            lab_execution: spec.lab_execution,
            runner: spec.runner,
        })
    }
    pub(crate) fn hosted(&self) -> Result<(&str, std::time::Duration)> {
        let host = self
            .connection
            .host
            .as_deref()
            .filter(|host| !host.is_empty())
            .ok_or_else(|| CliError::message("Hosted execution requires n8n.host"))?;
        let timeout = self.connection.timeout_ms.unwrap_or(30_000);
        if timeout == 0 {
            return Err(CliError::message("n8n.timeout_ms must be positive"));
        }
        Ok((host, std::time::Duration::from_millis(timeout)))
    }

    pub fn management(&self) -> Result<(&str, String)> {
        let key = env::var("N8N_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.connection.api_key.clone());
        match (self.connection.host.as_deref(), key) {
            (Some(host), Some(key)) if !host.is_empty() && !key.is_empty() => Ok((host, key)),
            _ => Err(CliError::message("Management requires a host and API key")),
        }
    }
    pub fn describe(&self) -> Value {
        let flows:Vec<_>=self.flows.iter().map(|f|json!({"slug":f.slug,"label":f.label,"compile":f.compile,"lab":f.lab,"conformance":f.record(),"sync":f.sync_id.is_some(),"webhook":f.webhook.is_some()})).collect();
        json!({"schema":1,"protocol":1,"project_root":self.root,"workflows":self.workflows,"prompts":self.prompts,"labs":self.labs,"cases":self.cases,"output":self.output,"flows":flows,"actions":["project describe","lab parse","compile --lint-only","compile","compile --check","runner describe","replay","run","compare","sync"]})
    }
    pub fn lab(&self, slug: &str) -> Result<Value> {
        if !self.flows.iter().any(|f| f.slug == slug && f.lab) {
            return Err(CliError::message(format!("Unknown or disabled lab {slug}")));
        }
        let path = resolve(&self.labs, Path::new(&format!("{slug}.md")))?;
        let sections = process_lab(&fs::read_to_string(path)?)
            .map_err(|e| CliError::message(e.to_string()))?;
        let mut globals = sections.iter().filter_map(|s| s.globals.as_deref());
        let global = globals.next();
        if globals.next().is_some() {
            return Err(CliError::message("Multiple globals sections"));
        }
        let mut tests = Vec::new();
        let mut titles = BTreeSet::new();
        for s in &sections {
            if let Some(vars) = &s.vars {
                if !titles.insert(&s.title) {
                    return Err(CliError::message("Duplicate lab test title"));
                }
                let inputs = compiled_test_variables(vars, global)?;
                tests.push(json!({"title":s.title,"inputs":inputs,"expectations":s.expectations,"valid":s.valid_test}));
            }
        }
        let sections: Vec<_> = sections
            .iter()
            .map(|section| {
                let kind = match section.r#type {
                    crate::lab::markdown::SectionType::Global => "global",
                    crate::lab::markdown::SectionType::Test => "test",
                    crate::lab::markdown::SectionType::Unknown => "unknown",
                };
                json!({"title":section.title,"type":kind,"validTest":section.valid_test,
                "vars":section.vars,"globals":section.globals,"prompt":section.prompt,
                "expectations":section.expectations})
            })
            .collect();
        Ok(json!({"flow":slug,"tests":tests,"sections":sections}))
    }
}
