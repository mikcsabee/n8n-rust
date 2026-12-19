use crate::{
    MessageError,
    llm::{ChatModel, Msg, ToolDef},
    memory::WindowMemory,
    run::Run,
};
use serde_json::{Value, json};

pub struct AgentParams<'a> {
    pub llm: &'a dyn ChatModel,
    pub model: &'a str,
    pub memory: Option<&'a mut WindowMemory>,
    pub history: Vec<Msg>,
    pub text: String,
    pub system: Option<String>,
    pub output_parser: Option<&'a ToolDef>,
}

pub async fn agent_run(
    r: &mut Run<'_>,
    node: &'static str,
    p: AgentParams<'_>,
) -> Result<Value, MessageError> {
    let mut messages = Vec::new();
    if let Some(system) = p.system.filter(|s| !s.is_empty()) {
        messages.push(Msg::system(system))
    }
    if let Some(memory) = p.memory.as_deref() {
        messages.extend(memory.load())
    }
    messages.extend(p.history);
    messages.push(Msg::user(&p.text));
    let (output, raw) = if let Some(tool) = p.output_parser {
        let reply = p
            .llm
            .complete_with_tools(p.model, &messages, std::slice::from_ref(tool))
            .await
            .map_err(|e| MessageError(e.to_string()))?;
        let [call] = reply.tool_calls.as_slice() else {
            return Err(MessageError("Expected one structured response".into()));
        };
        if call.name != tool.name {
            return Err(MessageError("Unexpected tool".into()));
        }
        super::parser::validate(&tool.schema, &call.args)?;
        let output = call
            .args
            .get("output")
            .ok_or_else(|| MessageError("Missing structured output".into()))?;
        (output.clone(), output.to_string())
    } else {
        let text = p
            .llm
            .complete(p.model, &messages)
            .await
            .map_err(|e| MessageError(e.to_string()))?;
        (Value::String(text.clone()), text)
    };
    if !p.text.is_empty() && !raw.is_empty() {
        if let Some(memory) = p.memory {
            memory.save(&p.text, &raw)
        }
        r.record_exchange(node, &p.text, &raw);
    }
    Ok(json!({"output":output}))
}
