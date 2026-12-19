//! The runtime every flow shares: the OpenRouter chat client, the per-run
//! memory, JS parsing/coercion semantics, the prompt files, and the
//! agent/chain node shapes. Hand-written; the generated per-flow code and
//! the backend both build on it.

pub mod contract;
pub mod error;
pub mod js;
pub mod llm;
pub mod memory;
pub mod nodes;
pub mod offline;
pub mod prompts;
pub mod run;
#[cfg(feature = "testing")]
pub mod runner;
#[cfg(feature = "testing")]
pub mod testing;

pub use error::{FlowError, FlowErrorAt, MessageError};
pub use prompts::{EmbeddedPrompts, PromptStore};
