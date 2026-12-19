//! The openRouterDecision node: the merged `{model, …response, stats?}`
//! item, with the n8n answer stats over the decision's `answers`.

use serde_json::{Map, Value};

use crate::error::MessageError;
use crate::js;
use crate::llm::{DecisionOptions, DecisionRequest};
use crate::run::Run;

/// The node's parameters, already evaluated.
pub struct DecisionParams {
    pub model: String,
    pub state: Value,
    pub questions: Value,
    pub options: DecisionOptions,
}

/// A state/questions parameter must be an object (or JSON text of one),
/// n8n's "is required" / "must be valid JSON" errors otherwise.
fn as_json_parameter(value: &Value, name: &str) -> Result<Map<String, Value>, MessageError> {
    if value.is_null() || value.as_str() == Some("") {
        return Err(MessageError(format!("{name} is required")));
    }
    if let Value::Object(map) = value {
        return Ok(map.clone());
    }
    let text = match value {
        Value::String(text) => text.clone(),
        other => js::json_to_string(other),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(MessageError(format!("{name} must be valid JSON"))),
    }
}

/// JS `Math.round(x)`: halves round towards +Infinity.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn round2(value: f64) -> f64 {
    js_round(value * 100.0) / 100.0
}

/// The `computeAnswerStats` port: min/max/average over the `noul`-typed
/// answers' finite numeric values, rounded to 2 decimal places. None when
/// nothing qualifies (the merged item omits `stats` then).
pub fn compute_answer_stats(answers: &Map<String, Value>) -> Option<Value> {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut count = 0usize;
    for answer in answers.values() {
        let Some(answer_object) = answer.as_object() else {
            continue;
        };
        if answer_object.get("type").and_then(Value::as_str) != Some("noul") {
            continue;
        }
        let Some(raw) = answer_object.get("noul") else {
            continue;
        };
        let value = js::json_to_number(raw);
        if !value.is_finite() {
            continue;
        }
        min = min.min(value);
        max = max.max(value);
        sum += value;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    Some(serde_json::json!({
        "min": round2(min),
        "max": round2(max),
        "average": round2(sum / count as f64),
    }))
}

/// The node: one decision call through the env's chat model, the response
/// merged under the model name with the stats folded in.
pub async fn open_router_decision(r: &Run<'_>, p: &DecisionParams) -> Result<Value, MessageError> {
    let state = as_json_parameter(&p.state, "State")?;
    let questions = as_json_parameter(&p.questions, "Questions")?;
    let request = DecisionRequest {
        model: p.model.clone(),
        state: Value::Object(state),
        questions: Value::Object(questions),
        options: p.options.clone(),
    };
    let decision = r
        .env()
        .llm
        .decide(&request)
        .await
        .map_err(|error| MessageError(error.to_string()))?;

    // {model, ...decision, stats?} — insertion order kept, so the merged
    // item's key order matches the TS spread.
    let mut merged = Map::new();
    merged.insert("model".to_string(), Value::String(p.model.clone()));
    let decision_object = match decision {
        Value::Object(map) => map,
        Value::Null => Map::new(),
        other => {
            return Err(MessageError(format!(
                "decision response is not an object: {}",
                js::json_to_string(&other)
            )));
        }
    };
    let stats = decision_object
        .get("answers")
        .and_then(Value::as_object)
        .and_then(compute_answer_stats);
    for (key, value) in decision_object {
        merged.insert(key, value);
    }
    if let Some(stats) = stats {
        merged.insert("stats".to_string(), stats);
    }
    Ok(Value::Object(merged))
}
