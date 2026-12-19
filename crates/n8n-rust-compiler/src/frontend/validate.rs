//! Validation of live nodes against the registry.
//!
//! FC201 unsupported type@version · FC202 node settings present ·
//! FC203 main-output fan-out · FC204 more than one model per root ·
//! FC205 parameters outside the supported subset (the validator's path in
//! the message). The idiom-only types are checked by the chat-history
//! matcher (FC501).

use serde_json::Value;

use crate::diagnostics::{DiagnosticCollector, Severity};
use crate::frontend::prune::LiveGraph;
use crate::frontend::registry::{is_idiom_only_type, lookup, registry_key};
use crate::schema::WorkflowNode;

/// Node settings the compiled subset never supports.
const REJECTED_NODE_SETTINGS: &[&str] = &[
    "disabled",
    "onError",
    "retryOnFail",
    "alwaysOutputData",
    "executeOnce",
];

fn setting_is_present(node: &WorkflowNode, setting: &str) -> bool {
    match setting {
        "disabled" => node.disabled.is_some(),
        "onError" => node.on_error.is_some(),
        "retryOnFail" => node.retry_on_fail.is_some(),
        "alwaysOutputData" => node.always_output_data.is_some(),
        "executeOnce" => node.execute_once.is_some(),
        _ => false,
    }
}

/// Deep-merges registry defaults under the node's parameters (collections
/// like `options` merge; arrays replace).
pub fn merge_defaults(
    parameters: &serde_json::Map<String, Value>,
    defaults: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut out = parameters.clone();
    merge_into(&mut out, defaults);
    out
}

fn merge_into(out: &mut serde_json::Map<String, Value>, defaults: &serde_json::Map<String, Value>) {
    for (key, value) in defaults {
        match (out.get(key), value) {
            (Some(existing), Value::Object(defaults_obj))
                if existing.is_object() && !defaults_obj.is_empty() =>
            {
                let existing_obj = existing.as_object().expect("checked").clone();
                let mut merged = existing_obj;
                merge_into(&mut merged, defaults_obj);
                out.insert(key.clone(), Value::Object(merged));
            }
            (Some(_), _) => {
                // Arrays and scalars: the node's value wins (arrays replace).
            }
            (None, value) => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
}

pub fn validate_graph(graph: &LiveGraph, flow: &str, collector: &mut DiagnosticCollector) {
    for node in graph
        .live
        .values()
        .chain(graph.sub_nodes.values().flatten().map(|s| &s.node))
    {
        let key = registry_key(&node.r#type, node.type_version);
        let Some(entry) = lookup(&node.r#type, node.type_version) else {
            collector.report(
                Severity::Error,
                "FC201",
                flow,
                format!("unsupported node type {key}"),
                Some(&node.name),
                None,
            );
            continue;
        };

        // FC202: node settings
        for setting in REJECTED_NODE_SETTINGS {
            if setting_is_present(node, setting) {
                collector.report(
                    Severity::Error,
                    "FC202",
                    flow,
                    format!("node setting '{setting}' is not supported in the compiled subset"),
                    Some(&node.name),
                    None,
                );
            }
        }

        // FC205: parameters outside the supported subset (validated against
        // the *normalized* parameters, i.e. after defaults are merged).
        // Idiom-only types are excluded: they already report FC501 here, and
        // their parameters are validated by the chat-history idiom matcher.
        if !is_idiom_only_type(&key) {
            let normalized = merge_defaults(&node.parameters, &entry.defaults);
            for (path, message) in (entry.params)(&normalized) {
                let display = if path.is_empty() {
                    "(root)".to_string()
                } else {
                    path.clone()
                };
                collector.report(
                    Severity::Error,
                    "FC205",
                    flow,
                    format!("parameter outside the supported subset: {display}: {message}"),
                    Some(&node.name),
                    if path.is_empty() { None } else { Some(&path) },
                );
            }
        }
    }

    // FC203: a main output with more than one live target (fan-out).
    for node in graph.live.values() {
        let mut by_output: std::collections::BTreeMap<usize, usize> = Default::default();
        for edge in graph.edges.iter().filter(|e| e.from == node.name) {
            *by_output.entry(edge.from_output).or_insert(0) += 1;
        }
        for (from_output, count) in by_output {
            if count > 1 {
                collector.report(
                    Severity::Error,
                    "FC203",
                    flow,
                    format!(
                        "main output {from_output} has {count} live targets (fan-out is not supported)"
                    ),
                    Some(&node.name),
                    None,
                );
            }
        }
    }

    // FC204: a root with more than one model.
    for (root_name, subs) in &graph.sub_nodes {
        let models: Vec<&str> = subs
            .iter()
            .filter(|s| s.kind == crate::frontend::prune::SubNodeKind::Model)
            .map(|s| s.node.name.as_str())
            .collect();
        if models.len() > 1 {
            collector.report(
                Severity::Error,
                "FC204",
                flow,
                format!(
                    "node has {} model sub-nodes ({}); at most one is supported",
                    models.len(),
                    models.join(", ")
                ),
                Some(root_name),
                None,
            );
        }
    }
}
