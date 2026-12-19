//! The agent node shape: system message, optional window memory, plain
//! history, then the input — with the exchange saved back to the memory.

use crate::llm::{ChatModel, LlmError, Msg};
use crate::memory::WindowMemory;

/// The agent node shape: system message (none when empty — n8n treats `""`
/// as falsy), then the memory window, then any plain history, then the input.
/// The output is not trimmed. When both input and output are non-empty, the
/// exchange is saved to the memory, like the runtime's agent.
pub async fn agent(
    llm: &dyn ChatModel,
    model: &str,
    system: &str,
    memory: Option<&mut WindowMemory>,
    history: &[Msg],
    text: &str,
) -> Result<String, LlmError> {
    let mut memory = memory;
    let mut msgs = Vec::new();
    if !system.is_empty() {
        msgs.push(Msg::system(system));
    }
    if let Some(memory) = memory.as_mut() {
        msgs.extend(memory.load());
    }
    msgs.extend(history.iter().cloned());
    msgs.push(Msg::user(text));

    let output = llm.complete(model, &msgs).await?;

    if let Some(memory) = memory.as_mut()
        && !text.is_empty()
        && !output.is_empty()
    {
        memory.save(text, &output);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ErrorKind, Role};
    use async_trait::async_trait;
    use serde_json::Value;
    use std::sync::Mutex;

    /// Records every call's messages and answers from a script.
    struct ScriptedLlm {
        calls: Mutex<Vec<(String, Vec<Msg>)>>,
        replies: Mutex<Vec<String>>,
    }

    impl ScriptedLlm {
        fn new(replies: Vec<String>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                replies: Mutex::new(replies),
            }
        }

        fn calls(&self) -> Vec<(String, Vec<Msg>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ChatModel for ScriptedLlm {
        async fn complete(&self, model: &str, msgs: &[Msg]) -> Result<String, LlmError> {
            self.calls
                .lock()
                .unwrap()
                .push((model.to_string(), msgs.to_vec()));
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
    async fn agent_empty_system_sends_no_system_message() {
        let scripted = ScriptedLlm::new(vec!["out".into()]);
        agent(&scripted, "m", "", None, &[], "hi")
            .await
            .expect("completes");
        let (_, msgs) = &scripted.calls()[0];
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, Role::User);
    }

    #[tokio::test]
    async fn agent_orders_system_memory_history_input() {
        let scripted = ScriptedLlm::new(vec!["out".into()]);
        let mut memory = WindowMemory::new(5);
        memory.save("old q", "old a");
        let history = vec![Msg::user("hist")];
        agent(&scripted, "m", "sys", Some(&mut memory), &history, "hi")
            .await
            .expect("completes");
        let (_, msgs) = &scripted.calls()[0];
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "user"]);
        assert_eq!(msgs[0].content, "sys");
        assert_eq!(msgs[1].content, "old q");
        assert_eq!(msgs[2].content, "old a");
        assert_eq!(msgs[3].content, "hist");
        assert_eq!(msgs[4].content, "hi");
    }

    #[tokio::test]
    async fn agent_saves_exchange_to_memory() {
        let scripted = ScriptedLlm::new(vec!["answer".into()]);
        let mut memory = WindowMemory::new(5);
        let output = agent(&scripted, "m", "sys", Some(&mut memory), &[], "hi")
            .await
            .expect("completes");
        assert_eq!(output, "answer"); // untrimmed
        let loaded = memory.load();
        assert_eq!(loaded[0], Msg::user("hi"));
        assert_eq!(loaded[1], Msg::assistant("answer"));
    }

    #[tokio::test]
    async fn agent_does_not_save_empty_output() {
        let scripted = ScriptedLlm::new(vec!["".into()]);
        let mut memory = WindowMemory::new(5);
        agent(&scripted, "m", "sys", Some(&mut memory), &[], "hi")
            .await
            .expect("completes");
        assert!(memory.load().is_empty());
    }

    #[tokio::test]
    async fn agent_output_is_not_trimmed() {
        let scripted = ScriptedLlm::new(vec!["  spaced  ".into()]);
        let output = agent(&scripted, "m", "sys", None, &[], "hi")
            .await
            .expect("completes");
        assert_eq!(output, "  spaced  ");
    }
}
