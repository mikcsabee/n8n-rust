use crate::{
    PromptStore,
    llm::{ChatModel, ErrorKind, LlmError, Msg},
    run::{FlowEnv, HttpClient, HttpRequest, HttpResponse},
};
use async_trait::async_trait;
use std::sync::atomic::{AtomicU64, Ordering};

/// Create one instance per execution to restart the UUID sequence.
#[derive(Default)]
pub struct Offline(AtomicU64);
impl Offline {
    pub fn uuid_source(&self) -> impl Fn() -> String + '_ {
        || uuid::Uuid::from_u128(self.0.fetch_add(1, Ordering::Relaxed) as u128 + 1).to_string()
    }
    pub fn env<'a>(
        &'a self,
        prompts: &'a dyn PromptStore,
        uuid: &'a (dyn Fn() -> String + Send + Sync),
    ) -> FlowEnv<'a> {
        FlowEnv {
            llm: self,
            http: self,
            prompts,
            uuid,
            callbacks: None,
            observer: None,
            openrouter_api_key: "",
            openrouter_base_url: None,
        }
    }
}
#[async_trait]
impl ChatModel for Offline {
    async fn complete(&self, _: &str, _: &[Msg]) -> Result<String, LlmError> {
        Err(LlmError {
            kind: ErrorKind::Decode,
            message: "Chat unavailable offline".into(),
        })
    }
}
#[async_trait]
impl HttpClient for Offline {
    async fn request(&self, _: HttpRequest) -> Result<HttpResponse, String> {
        Err("HTTP unavailable offline".into())
    }
}
