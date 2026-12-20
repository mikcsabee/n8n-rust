use clap::Parser;

#[derive(Parser)]
#[command(
    name = "n8n-rust",
    version,
    about = "Independent n8n workflow toolchain"
)]
struct Args {
    #[arg(long, global = true)]
    project: Option<std::path::PathBuf>,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(clap::Subcommand)]
enum Command {
    /// List the tested subset, default parameters and remaining candidates.
    Compatibility,
    #[command(visible_alias = "single", group(clap::ArgGroup::new("source").args(["input","scenario","test"]).required(true)))]
    Run {
        #[arg(long, value_enum, default_value = "rust")]
        engine: n8n_rust_cli::engine::Engine,
        #[command(flatten)]
        input: ExecutionInput,
    },
    #[command(group(clap::ArgGroup::new("source").args(["input","scenario","test"]).required(true)))]
    Compare {
        #[command(flatten)]
        input: ExecutionInput,
    },
    Sync {
        #[arg(long)]
        recorder: Option<std::path::PathBuf>,
        #[arg(long)]
        verify: bool,
    },
    #[command(group(clap::ArgGroup::new("source").args(["input","scenario","test"]).required(true)))]
    Perf {
        #[arg(long, value_enum, default_value = "rust")]
        engine: n8n_rust_cli::engine::Engine,
        #[command(flatten)]
        input: ExecutionInput,
        #[arg(long, default_value_t = 3)]
        iterations: u16,
    },
    Full,
    Runner {
        #[command(subcommand)]
        command: RunnerAction,
    },
    Replay {
        #[arg(long)]
        flow: String,
        #[arg(long)]
        scenario: String,
        #[arg(long)]
        trace: bool,
    },
    Project {
        #[command(subcommand)]
        command: ProjectAction,
    },
    Lab {
        #[command(subcommand)]
        command: LabAction,
    },
    LabParse {
        #[arg(long)]
        flow: String,
    },
    Compile {
        #[arg(long, conflicts_with = "check")]
        lint_only: bool,
        #[arg(long, conflicts_with_all = ["flows", "discover"])]
        check: bool,
        /// Override the built local recorder entry point.
        #[arg(long)]
        recorder: Option<std::path::PathBuf>,
        /// Inspect a local workflow directory without a project file.
        #[arg(
            long,
            value_name = "DIRECTORY",
            conflicts_with = "project",
            requires = "lint_only"
        )]
        discover: Option<std::path::PathBuf>,
        #[arg(long)]
        strict: bool,
        #[arg(long, value_delimiter = ',', requires = "lint_only")]
        flows: Vec<String>,
    },
}
#[derive(clap::Subcommand)]
enum RunnerAction {
    Describe,
}
#[derive(clap::Subcommand)]
enum ProjectAction {
    Describe,
}
#[derive(clap::Subcommand)]
enum LabAction {
    Run {
        #[arg(long, value_enum, default_value = "rust")]
        engine: n8n_rust_cli::engine::Engine,
        #[arg(long)]
        flow: String,
        #[arg(long)]
        test: Option<String>,
    },
    Parse {
        #[arg(long)]
        flow: String,
    },
}
#[derive(clap::Args)]
#[group(skip)]
struct ExecutionInput {
    #[arg(long)]
    flow: String,
    #[arg(long)]
    input: Option<std::path::PathBuf>,
    #[arg(long)]
    scenario: Option<String>,
    #[arg(long)]
    test: Option<String>,
    #[arg(long)]
    trace: bool,
}
impl ExecutionInput {
    fn source(&self) -> n8n_rust_cli::execution::InputSource {
        use n8n_rust_cli::execution::InputSource;
        if let Some(path) = &self.input {
            InputSource::File(path.clone())
        } else if let Some(case) = &self.scenario {
            InputSource::Scenario(case.clone())
        } else {
            InputSource::Test(self.test.clone().expect("required input group"))
        }
    }
}
use n8n_rust_cli::{error::CliError, project::Project};
fn execute(args: Args) -> Result<serde_json::Value, CliError> {
    if let Command::Compile {
        discover: Some(dir),
        strict,
        flows,
        ..
    } = &args.command
    {
        return n8n_rust_cli::compile::discover(dir, *strict, flows);
    }
    use n8n_rust_cli::engine::Engine;
    let catalog_only = match &args.command {
        Command::Project { .. }
        | Command::Sync { .. }
        | Command::LabParse { .. }
        | Command::Lab {
            command: LabAction::Parse { .. },
        }
        | Command::Full => true,
        Command::Lab {
            command:
                LabAction::Run {
                    engine: Engine::Rust,
                    ..
                },
        } => true,
        Command::Run {
            engine: Engine::Rust,
            input,
        }
        | Command::Perf {
            engine: Engine::Rust,
            input,
            ..
        } => input.test.is_some(),
        _ => false,
    };
    let load = || {
        if catalog_only {
            Project::load_catalog(args.project)
        } else {
            Project::load(args.project)
        }
    };
    Ok(match args.command {
        Command::Run { engine, input } => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(n8n_rust_cli::execution::direct(
                &load()?,
                &input.flow,
                input.source(),
                Some(engine),
                input.trace,
            ))?,
        Command::Compare { input } => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(n8n_rust_cli::execution::direct(
                &load()?,
                &input.flow,
                input.source(),
                None,
                input.trace,
            ))?,
        Command::Compatibility => {
            let mut report = n8n_rust_compiler::frontend::registry::compatibility().clone();
            report["aliases"] = serde_json::to_value(n8n_rust_compiler::compile::aliases())?;
            report
        }
        Command::Project { .. } => load()?.describe(),
        Command::Sync { recorder, verify } => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(n8n_rust_cli::sync::sync(
                &load()?,
                recorder.as_deref(),
                verify,
            ))?,
        Command::Lab {
            command: LabAction::Run { flow, test, engine },
        } => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(n8n_rust_cli::batch::lab(
                &load()?,
                Some(&flow),
                test.as_deref(),
                engine,
            ))?,
        Command::Full => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(n8n_rust_cli::batch::lab(
                &load()?,
                None,
                None,
                n8n_rust_cli::engine::Engine::Rust,
            ))?,
        Command::Perf {
            input,
            iterations,
            engine,
        } => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(n8n_rust_cli::batch::perf(
                &load()?,
                &input.flow,
                input.source(),
                iterations,
                engine,
            ))?,
        Command::Runner { .. } => n8n_rust_cli::runner::describe(&load()?)?,
        Command::Replay {
            flow,
            scenario,
            trace,
        } => n8n_rust_cli::runner::replay(&load()?, &flow, &scenario, trace)?,
        Command::Lab {
            command: LabAction::Parse { flow },
        }
        | Command::LabParse { flow } => load()?.lab(&flow)?,
        Command::Compile {
            strict,
            flows,
            lint_only: true,
            ..
        } => n8n_rust_cli::compile::lint(&load()?, strict, &flows)?,
        Command::Compile {
            strict,
            check,
            recorder,
            ..
        } => n8n_rust_cli::generate::compile(&load()?, check, strict, recorder.as_deref())?,
    })
}
fn main() -> std::process::ExitCode {
    let raw: Vec<_> = std::env::args_os().collect();
    let wants_json = raw.iter().any(|arg| arg == "--json");
    let args = match Args::try_parse_from(raw) {
        Ok(args) => args,
        Err(error) if wants_json && error.use_stderr() => {
            println!(
                "{}",
                serde_json::json!({"ok":false,"error":error.to_string(),"results":[],"diagnostics":[],"stale":[],"caseCount":0,"changedPaths":[]})
            );
            return std::process::ExitCode::FAILURE;
        }
        Err(error) => error.exit(),
    };
    let replay = matches!(
        args.command,
        Command::Replay { .. } | Command::Run { .. } | Command::Compare { .. }
    );
    let json = args.json;
    let result = execute(args).unwrap_or_else(|e| {
        if replay {
            serde_json::json!({"ok":false,"status":"incomplete","protocol":1,"error":e.to_string(),"differences":[]})
        } else {
            serde_json::json!({"ok":false,"error":e.to_string(),"results":[],"diagnostics":[],"stale":[],"caseCount":0,"changedPaths":[]})
        }
    });
    if json {
        println!("{result}")
    } else {
        println!("{result:#}")
    }
    if replay && result["status"] == "incomplete" {
        std::process::ExitCode::from(2)
    } else if result["ok"] == false {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
