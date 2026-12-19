//! The chain node shape: leading messages, then the input, response trimmed.

use serde_json::{Map, Value};

use crate::error::MessageError;
use crate::llm::{ChatModel, LlmError, Msg};

/// The chain node shape: leading messages (typically one system prompt),
/// then the input, and the response trimmed into the node's `text`.
pub async fn chain(
    llm: &dyn ChatModel,
    model: &str,
    system: &str,
    text: &str,
) -> Result<String, LlmError> {
    let mut msgs = Vec::new();
    if !system.is_empty() {
        msgs.push(Msg::system(system));
    }
    msgs.push(Msg::user(text));
    let output = llm.complete(model, &msgs).await?;
    Ok(output.trim().to_string())
}

/// One chainLlm@1.7 message: "system" (n8n's default), "ai" or "human".
pub struct ChainMessage {
    pub ty: String,
    pub message: String,
}

/// The full chainLlm node: the messageValues become the leading messages
/// (their braces are escaped in n8n, so the texts are literal), then a
/// human message with the query, and the response shaped per n8n's
/// `formatResponse` (with `shouldUnwrapObjects`, 1.7).
pub async fn chain_messages(
    llm: &dyn ChatModel,
    model: &str,
    messages: &[ChainMessage],
    text: &str,
) -> Result<Value, MessageError> {
    let mut msgs = Vec::new();
    for value in messages {
        match value.ty.as_str() {
            "system" => msgs.push(Msg::system(value.message.clone())),
            "ai" => msgs.push(Msg::assistant(value.message.clone())),
            "human" => msgs.push(Msg::user(value.message.clone())),
            other => return Err(MessageError(format!("Invalid message type '{other}'"))),
        }
    }
    msgs.push(Msg::user(text.to_string()));

    let response = llm
        .complete(model, &msgs)
        .await
        .map_err(|error| MessageError(error.to_string()))?;
    // n8n's `formatResponse` dispatches on the model content's JS type:
    // a string trims into `{text}`. The Rust transport's `complete` always
    // returns the text content — a string, never a structured value — so
    // the string branch is the only reachable one; JSON-parsing the text
    // to guess at the object/array/`{response}` branches would misshape
    // plain-string replies that happen to parse (`"true"` is the string
    // `"true"`, not the boolean).
    Ok(Value::Object(Map::from_iter([(
        "text".to_string(),
        Value::String(response.trim().to_string()),
    )])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ErrorKind;
    use async_trait::async_trait;
    use serde_json::Value;
    use std::sync::Mutex;

    struct ScriptedLlm {
        calls: Mutex<Vec<Vec<Msg>>>,
        replies: Mutex<Vec<String>>,
    }

    impl ScriptedLlm {
        fn new(replies: Vec<String>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                replies: Mutex::new(replies),
            }
        }

        fn calls(&self) -> Vec<Vec<Msg>> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ChatModel for ScriptedLlm {
        async fn complete(&self, _model: &str, msgs: &[Msg]) -> Result<String, LlmError> {
            self.calls.lock().unwrap().push(msgs.to_vec());
            match self.replies.lock().unwrap().pop() {
                Some(reply) => Ok(reply),
                None => Err(LlmError {
                    kind: ErrorKind::Decode,
                    message: "script exhausted".into(),
                }),
            }
        }

        async fn decide(&self, _req: &crate::llm::DecisionRequest) -> Result<Value, LlmError> {
            unimplemented!("no decision in these tests")
        }
    }

    #[tokio::test]
    async fn chain_trims_and_orders_messages() {
        let scripted = ScriptedLlm::new(vec!["  trimmed  ".into()]);
        let output = chain(&scripted, "m", "sys", "hi").await.expect("completes");
        assert_eq!(output, "trimmed");
        let msgs = &scripted.calls()[0];
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["system", "user"]);
    }

    #[tokio::test]
    async fn chain_without_system_sends_input_only() {
        let scripted = ScriptedLlm::new(vec!["ok".into()]);
        chain(&scripted, "m", "", "hi").await.expect("completes");
        let msgs = &scripted.calls()[0];
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, crate::llm::Role::User);
    }
}
