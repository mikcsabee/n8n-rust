use n8n_rust_runtime::{FlowError, contract::FlowMeta, prompts::{EmbeddedPrompts,PromptError}, run::FlowEnv, runner::{Registry,serve}};
use serde_json::Value;

#[path = GENERATED_PATH]
mod generated;
struct Flows;
impl Registry for Flows {
    fn metadata(&self) -> &'static [FlowMeta] { generated::FLOW_META }
    fn defaults(&self, slug: &str) -> Option<Value> { generated::input_defaults(slug) }
    fn validate(&self, slug: &str, input: &Value) -> Result<(), FlowError> { generated::validate_inputs(slug, input) }
    fn prompts(&self) -> Result<EmbeddedPrompts, PromptError> { generated::prompts::embedded() }
    async fn run(&self, slug: &str, input: Value, env: &FlowEnv<'_>) -> Result<Value, FlowError> {
        generated::run_json(slug, input, env).await
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    serve(&Flows, env!("N8N_RUST_GENERATION"), env!("N8N_RUST_EXECUTABLE")).await
}
