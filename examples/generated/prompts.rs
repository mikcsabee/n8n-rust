pub fn embedded() -> Result<n8n_rust_runtime::EmbeddedPrompts,n8n_rust_runtime::prompts::PromptError>{
 n8n_rust_runtime::EmbeddedPrompts::new(&[
("parcel.md",include_str!("../flows/parcel.md")),
])
}
