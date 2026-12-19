//! The `booleanParse` port: resolves a boolean from a raw LLM response.

use serde_json::Value;

use crate::error::MessageError;

/// Resolves a boolean from a raw response, stripping code fences from string
/// responses, taking `.output` when the value is an object. Error texts
/// mirror the TypeScript node.
/// The booleanParse node over its whole input item: resolves from
/// `json.text ?? json.output`, strips code fences, and returns
/// `{ ...json, output }`.
pub fn boolean_parse_item(item: &serde_json::Value) -> Result<serde_json::Value, MessageError> {
    let raw = item
        .get("text")
        .filter(|value| !value.is_null())
        .or_else(|| item.get("output"))
        .ok_or_else(|| MessageError("No text or output field found in input item".to_string()))?;
    let value = match raw {
        serde_json::Value::String(text) => {
            let parsed: serde_json::Value =
                serde_json::from_str(&strip_code_fence(text)).map_err(|_| {
                    MessageError(format!(
                        "Invalid boolean response: {}",
                        strip_code_fence(text)
                    ))
                })?;
            parsed
        }
        other => other.clone(),
    };
    let value = match value {
        serde_json::Value::Object(ref map) => map.get("output").cloned().unwrap_or(value.clone()),
        other => other,
    };
    match value {
        serde_json::Value::Bool(b) => {
            let mut out = match item {
                serde_json::Value::Object(map) => map.clone(),
                _ => serde_json::Map::new(),
            };
            out.insert("output".to_string(), serde_json::Value::Bool(b));
            Ok(serde_json::Value::Object(out))
        }
        other => Err(MessageError(format!(
            "Expected boolean, received: {}",
            serde_json::to_string(&other).unwrap_or_default()
        ))),
    }
}

pub fn boolean_parse(raw: &str) -> Result<bool, MessageError> {
    let cleaned = strip_code_fence(raw);
    let value: Value = serde_json::from_str(&cleaned)
        .map_err(|_| MessageError(format!("Invalid boolean response: {cleaned}")))?;
    let value = match value {
        Value::Object(map) => map.get("output").cloned().unwrap_or(Value::Null),
        other => other,
    };
    match value {
        Value::Bool(boolean) => Ok(boolean),
        other => Err(MessageError(format!(
            "Expected boolean, received: {}",
            serde_json::to_string(&other).expect("plain JSON serializes")
        ))),
    }
}

/// Trims and strips a leading ```` ```json ````/```` ``` ```` fence and a
/// trailing ```` ``` ````, like the TypeScript node's `stripCodeFence`.
fn strip_code_fence(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(str::trim_start)
        .unwrap_or(trimmed);
    let without_suffix = without_prefix
        .strip_suffix("```")
        .map(str::trim_end)
        .unwrap_or(without_prefix);
    without_suffix.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_parse_fenced_json() {
        assert!(boolean_parse("```json\n{\"output\": true}\n```").expect("parses"));
    }

    #[test]
    fn boolean_parse_plain() {
        assert!(boolean_parse(" true ").expect("parses"));
        assert!(!boolean_parse("false").expect("parses"));
    }

    #[test]
    fn boolean_parse_output_field() {
        assert!(boolean_parse("{\"output\": true}").expect("parses"));
    }

    #[test]
    fn boolean_parse_yes_is_an_error() {
        // n8n's node rejects anything that is not JSON: "yes" does not parse.
        let error = boolean_parse("yes").expect_err("not JSON");
        assert_eq!(error.0, "Invalid boolean response: yes");
    }

    #[test]
    fn boolean_parse_non_bool_json_is_an_error() {
        let error = boolean_parse("42").expect_err("not a boolean");
        assert_eq!(error.0, "Expected boolean, received: 42");
    }
}
