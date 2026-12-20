use crate::MessageError;
use serde_json::Value;

pub struct FilterOptions {
    pub combinator: String,
    pub case_sensitive: bool,
    pub loose_type_validation: bool,
}
pub struct FilterCondition {
    pub ty: &'static str,
    pub left: Value,
    pub operation: String,
    pub right: Option<Value>,
    pub right_type: Option<&'static str>,
}

pub fn if_filter(
    options: &FilterOptions,
    conditions: &[FilterCondition],
) -> Result<bool, MessageError> {
    let all = match options.combinator.as_str() {
        "and" => true,
        "or" => false,
        _ => return Err(MessageError("Unknown If combinator".into())),
    };
    if conditions.is_empty() {
        return Err(MessageError("Missing If conditions".into()));
    }
    let mut result = all;
    for c in conditions {
        if let ("array", "empty" | "notEmpty") = (c.ty, c.operation.as_str()) {
            let array = c
                .left
                .as_array()
                .ok_or_else(|| MessageError("Expected array in If".into()))?;
            let matched = array.is_empty() == (c.operation == "empty");
            result = if all {
                result && matched
            } else {
                result || matched
            };
            continue;
        }
        let check = |v: &Value| {
            if !matches!(c.ty, "string" | "boolean" | "number") {
                return Err(MessageError("Unsupported If type".into()));
            }
            let value = super::coerce::convert(v, c.ty)?;
            if !options.loose_type_validation && &value != v {
                return Err(MessageError(format!("Expected {} in If", c.ty)));
            }
            Ok(value)
        };
        let left = check(&c.left)?;
        let matched = match (&left, c.operation.as_str()) {
            (Value::Bool(b), "true") => *b,
            (Value::Bool(b), "false") => !*b,
            (_, op) => {
                let right = check(
                    c.right
                        .as_ref()
                        .ok_or_else(|| MessageError("Missing right operand".into()))?,
                )?;
                let fold = |s: &str| {
                    if options.case_sensitive {
                        s.to_owned()
                    } else {
                        s.to_lowercase()
                    }
                };
                match (&left, &right, op) {
                    (Value::String(a), Value::String(b), "contains") => fold(a).contains(&fold(b)),
                    (Value::String(a), Value::String(b), "equals" | "notEquals") => {
                        (fold(a) == fold(b)) == (op == "equals")
                    }
                    (Value::Number(a), Value::Number(b), _) => {
                        let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
                        match op {
                            "gt" => a > b,
                            "gte" => a >= b,
                            "lt" => a < b,
                            "lte" => a <= b,
                            "equals" => a == b,
                            "notEquals" => a != b,
                            _ => {
                                return Err(MessageError(format!(
                                    "Unsupported number operation {op}"
                                )));
                            }
                        }
                    }
                    (_, _, "equals" | "notEquals") => (left == right) == (op == "equals"),
                    _ => return Err(MessageError(format!("Unsupported If operation {op}"))),
                }
            }
        };
        result = if all {
            result && matched
        } else {
            result || matched
        };
    }
    Ok(result)
}
