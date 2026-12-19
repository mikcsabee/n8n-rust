use crate::{MessageError, js};
use serde_json::{Map, Value};

pub struct Assignment {
    pub name: String,
    pub ty: &'static str,
    pub value: Value,
}

pub fn set_raw(input: &Value) -> Result<Value, MessageError> {
    let value = match input {
        Value::String(s) => {
            serde_json::from_str(s).map_err(|e| MessageError(format!("Invalid Set JSON: {e}")))?
        }
        value => value.clone(),
    };
    if !value.is_object() {
        return Err(MessageError("Set requires a JSON object".into()));
    }
    Ok(value)
}

pub(crate) fn convert(v: &Value, ty: &str) -> Result<Value, MessageError> {
    let invalid = || MessageError(format!("Expected {ty}"));
    match ty {
        "string" => Ok(Value::String(if v.is_object() || v.is_array() {
            v.to_string()
        } else {
            js::json_to_string(v)
        })),
        "number" if v.is_number() => Ok(v.clone()),
        "number" if v.is_string() => serde_json::Number::from_f64(js::json_to_number(v))
            .map(Value::Number)
            .ok_or_else(invalid),
        "boolean" => match js::json_to_string(v).as_str() {
            "true" | "1" => Ok(Value::Bool(true)),
            "false" | "0" => Ok(Value::Bool(false)),
            _ => Err(invalid()),
        },
        "object" => set_raw(v),
        "array" => {
            let a = if let Some(s) = v.as_str() {
                serde_json::from_str(s).map_err(|_| invalid())?
            } else {
                v.clone()
            };
            a.is_array().then_some(a).ok_or_else(invalid)
        }
        _ => Err(invalid()),
    }
}

pub fn set_fields(fields: &[Assignment]) -> Result<Value, MessageError> {
    let mut out = Map::new();
    for f in fields {
        if f.name.contains('.') || f.name.contains('[') {
            return Err(MessageError("Nested Set paths are unsupported".into()));
        }
        out.insert(
            f.name.clone(),
            convert(&f.value, f.ty).map_err(|e| MessageError(format!("{}: {e}", f.name)))?,
        );
    }
    Ok(Value::Object(out))
}
