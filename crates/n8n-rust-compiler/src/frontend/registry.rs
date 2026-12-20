use serde_json::{Map, Value, json};
pub fn compatibility() -> &'static Value {
    static REPORT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../compatibility.json"))
            .expect("bundled compatibility report")
    });
    &REPORT
}
type Params = Map<String, Value>;
type Issues = Vec<(String, String)>;
pub struct Entry {
    pub defaults: Params,
    pub params: fn(&Params) -> Issues,
}
pub fn js_number_string(v: f64) -> String {
    n8n_rust_runtime::js::js_string(v)
}
pub fn registry_key(name: &str, version: f64) -> String {
    format!("{name}@{}", js_number_string(version))
}
pub fn is_idiom_only_type(key: &str) -> bool {
    matches!(
        key,
        "@n8n/n8n-nodes-langchain.memoryManager@1.1"
            | "n8n-nodes-base.splitOut@1"
            | "n8n-nodes-base.splitInBatches@3"
            | "n8n-nodes-base.aggregate@1"
    )
}
fn allowed(p: &Params, keys: &[&str]) -> Issues {
    p.keys()
        .filter(|k| !keys.contains(&k.as_str()))
        .map(|k| (k.clone(), "unsupported parameter".into()))
        .collect()
}
fn set(p: &Params) -> Issues {
    let mut errors = allowed(
        p,
        &[
            "mode",
            "include",
            "includeOtherFields",
            "jsonOutput",
            "assignments",
            "options",
        ],
    );
    if let Some(fields) = p
        .get("assignments")
        .and_then(|a| a["assignments"].as_array())
    {
        let mut names = std::collections::BTreeSet::new();
        for (i, field) in fields.iter().enumerate() {
            if !field["name"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && !s.starts_with('=') && names.insert(s))
                || !matches!(
                    field["type"].as_str(),
                    Some("string" | "number" | "boolean" | "object" | "array")
                )
                || field.get("value").is_none()
            {
                errors.push((
                    format!("assignments.assignments[{i}]"),
                    "Expected a unique literal name, supported type and value".into(),
                ));
            }
        }
    }
    match p["mode"].as_str() {
        Some("raw") if p.contains_key("jsonOutput") => {}
        Some("manual")
            if p.get("assignments")
                .is_some_and(|a| a["assignments"].is_array()) => {}
        _ => errors.push((
            "mode".into(),
            "expected raw with jsonOutput or manual with assignments".into(),
        )),
    }
    if p.get("includeOtherFields") != Some(&Value::Bool(false))
        || p.get("include").is_some_and(|v| v != "none")
        || p.get("options").is_some_and(|o| o != &json!({}))
    {
        errors.push((
            "options".into(),
            "only default Set options supported".into(),
        ))
    }
    errors
}
fn predicate(p: &Params) -> Issues {
    let mut errors = allowed(p, &["conditions", "looseTypeValidation", "options"]);
    if !p["looseTypeValidation"].is_boolean()
        || !p["options"]
            .as_object()
            .is_some_and(|o| o.iter().all(|(k, v)| k == "ignoreCase" && v.is_boolean()))
    {
        errors.push(("options".into(), "Unsupported If options".into()));
    }
    let Some(group) = p.get("conditions") else {
        return vec![("conditions".into(), "Missing If conditions".into())];
    };
    let Some(conditions) = group["conditions"].as_array().filter(|a| !a.is_empty()) else {
        return vec![(
            "conditions".into(),
            "Expected a nonempty array of conditions".into(),
        )];
    };
    if group
        .get("combinator")
        .is_some_and(|v| v != "and" && v != "or")
    {
        errors.push((
            "conditions.combinator".into(),
            "Expected combinator 'and' or 'or'".into(),
        ))
    }
    for (i, c) in conditions.iter().enumerate() {
        let op = c["operator"]["operation"].as_str().unwrap_or("");
        let supported = match c["operator"]["type"].as_str() {
            Some("boolean") => matches!(op, "true" | "false" | "equals" | "notEquals"),
            Some("number") => matches!(op, "gt" | "gte" | "lt" | "lte" | "equals" | "notEquals"),
            Some("string") => matches!(op, "equals" | "notEquals" | "contains"),
            Some("array") => matches!(op, "empty" | "notEmpty"),
            _ => false,
        };
        if !supported
            || c.get("leftValue").is_none()
            || (!matches!(op, "true" | "false" | "empty" | "notEmpty")
                && c.get("rightValue").is_none())
        {
            errors.push((
                format!("conditions.conditions[{i}]"),
                "Unsupported or incomplete predicate".into(),
            ))
        }
    }
    errors
}
fn decision(p: &Params) -> Issues {
    let mut errors = allowed(p, &["model", "state", "questions", "options"]);
    if !p
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        errors.push(("model".into(), "Expected a model name or expression".into()));
    }
    for field in ["state", "questions"] {
        if !p.get(field).is_some_and(|v| v.is_object() || v.is_string()) {
            errors.push((field.into(), "Expected an object or JSON parameter".into()))
        }
    }
    if !p["options"].as_object().is_some_and(|o| {
        o.iter().all(|(k, v)| match k.as_str() {
            "timeout" => v.as_f64().is_some_and(|n| n > 0.0),
            "baseUrl" => v.is_string(),
            _ => false,
        })
    }) {
        errors.push(("options".into(), "Unsupported decision options".into()))
    }
    errors
}

pub fn lookup(name: &str, version: f64) -> Option<Entry> {
    let key = registry_key(name, version);
    let (defaults, params): (Value, fn(&Params) -> Issues) = match key.as_str() {
        "n8n-nodes-base.manualTrigger@1"
        | "n8n-nodes-base.callback@1"
        | "n8n-nodes-base.booleanParse@1" => (json!({}), |p| allowed(p, &[])),
        "n8n-nodes-base.set@3.4" => (json!({}), set),
        "n8n-nodes-base.merge@3.2" => (json!({"mode":"append"}), |p| {
            if p["mode"] == "append" {
                allowed(p, &["mode"])
            } else {
                vec![("mode".into(), "expected append".into())]
            }
        }),
        "n8n-nodes-base.crypto@1" => (json!({}), |p| {
            if p.get("action").and_then(Value::as_str) == Some("generate")
                && ["type", "encodingType"]
                    .iter()
                    .all(|key| p.get(*key).is_none_or(|value| value == "uuid"))
            {
                allowed(p, &["action", "type", "encodingType", "dataPropertyName"])
            } else {
                vec![("type".into(), "expected generate uuid".into())]
            }
        }),
        "n8n-nodes-base.if@2.3" => (json!({}), predicate),
        "n8n-nodes-base.mdprompt@1" => (json!({}), |p| match p["mode"].as_str() {
            Some("load") if p.contains_key("filePath") => allowed(p, &["mode", "filePath"]),
            Some("compile") if p.contains_key("prompt") => {
                allowed(p, &["mode", "prompt", "variables"])
            }
            _ => vec![(
                "mode".into(),
                "expected load with filePath or compile with prompt".into(),
            )],
        }),
        "n8n-nodes-base.openRouterDecision@1" => (json!({}), decision),
        "n8n-nodes-base.httpRequest@4.3" => {
            (json!({"authentication":"none","method":"GET"}), |p| {
                allowed(
                    p,
                    &[
                        "authentication",
                        "method",
                        "url",
                        "nodeCredentialType",
                        "sendBody",
                        "contentType",
                        "specifyBody",
                        "jsonBody",
                        "bodyParameters",
                        "options",
                    ],
                )
            })
        }
        "@n8n/n8n-nodes-langchain.agent@3" | "@n8n/n8n-nodes-langchain.chainLlm@1.7" => {
            (json!({}), |p| {
                let mut errors = allowed(
                    p,
                    &[
                        "promptType",
                        "text",
                        "options",
                        "messages",
                        "hasOutputParser",
                        "batching",
                    ],
                );
                if p.get("batching").is_some_and(|value| value != &json!({})) {
                    errors.push((
                        "batching".into(),
                        "Only default batching is supported".into(),
                    ));
                }
                errors
            })
        }
        "@n8n/n8n-nodes-langchain.lmChatOpenRouter@1" => {
            (json!({}), |p| allowed(p, &["model", "options"]))
        }
        "@n8n/n8n-nodes-langchain.memoryBufferWindow@1.3" => (json!({}), |p| {
            allowed(p, &["sessionIdType", "sessionKey", "contextWindowLength"])
        }),
        "@n8n/n8n-nodes-langchain.outputParserStructured@1.3" => (json!({}), |p| {
            allowed(p, &["schemaType", "inputSchema", "jsonSchemaExample"])
        }),
        k if is_idiom_only_type(k) => (json!({}), |_| vec![]),
        _ => return None,
    };
    Some(Entry {
        defaults: compatibility()["tested"]
            .get(&key)
            .unwrap_or(&defaults)
            .as_object()
            .unwrap()
            .clone(),
        params,
    })
}
