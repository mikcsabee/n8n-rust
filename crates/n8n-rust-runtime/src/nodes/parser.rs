use crate::{MessageError, llm::ToolDef};
use serde_json::Value;

pub fn structured_parser(schema: Value) -> ToolDef {
    ToolDef {
        name: "format_final_json_response".into(),
        description: "Return the final structured response.".into(),
        schema: serde_json::json!({
          "$schema":"http://json-schema.org/draft-07/schema#",
          "type":"object","properties":{"output":schema},
          "required":["output"],"additionalProperties":false
        }),
    }
}

/// Validate the supported JSON Schema subset. Reject unknown constraints.
pub fn validate(schema: &Value, value: &Value) -> Result<(), MessageError> {
    let invalid = || MessageError("Invalid structured response or unsupported schema".into());
    let fields = schema.as_object().ok_or_else(invalid)?;
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "$schema"
                | "description"
                | "title"
                | "type"
                | "properties"
                | "additionalProperties"
                | "required"
                | "items"
                | "enum"
        )
    }) {
        return Err(invalid());
    }
    if let Some(choices) = fields.get("enum")
        && !choices.as_array().is_some_and(|a| a.contains(value))
    {
        return Err(invalid());
    }
    match schema["type"].as_str() {
        Some("object") if value.is_object() => {
            let props = schema["properties"].as_object().ok_or_else(invalid)?;
            if let Some(required) = fields.get("required") {
                for key in required.as_array().ok_or_else(invalid)? {
                    if value.get(key.as_str().ok_or_else(invalid)?).is_none() {
                        return Err(invalid());
                    }
                }
            }
            for (k, v) in value.as_object().unwrap() {
                if let Some(s) = props.get(k) {
                    validate(s, v)?
                } else if schema["additionalProperties"] != true {
                    return Err(invalid());
                }
            }
        }
        Some("array") if value.is_array() => {
            for v in value.as_array().unwrap() {
                validate(&schema["items"], v)?
            }
        }
        Some("string") if value.is_string() => {}
        Some("number") if value.is_number() => {}
        Some("integer") if value.is_i64() || value.is_u64() => {}
        Some("boolean") if value.is_boolean() => {}
        Some("null") if value.is_null() => {}
        _ => return Err(invalid()),
    }
    Ok(())
}
