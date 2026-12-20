//! The chat-history idiom.
//!
//! Recognize a persisted chat history array loaded
//! through a subgraph — If(empty) → Set → Split Out → Loop Over Items →
//! Aggregate + Load Messages → AI Agent — whose only job is to replay that
//! array into the agent's memoryBufferWindow one item at a time. The compiled
//! form replaces the whole subgraph with a plain `history` array, so the
//! matcher runs before structuring and *mutates* the live graph: the six
//! loop nodes are removed, the If's predecessor is wired straight to the
//! agent, and structuring/lint/lowering see a clean DAG.
//!
//! Mismatches report FC501 naming the first node that doesn't fit; with no
//! memoryManager, every live idiom-only node reports FC501.

use std::collections::HashSet;

use serde_json::Value;

use crate::diagnostics::{DiagnosticCollector, Severity};
use crate::expr::analyze::analyze_code;
use crate::expr::split::split_parameter_value;
use crate::frontend::prune::{Edge, LiveGraph, SubNodeKind};
use crate::frontend::registry::{is_idiom_only_type, registry_key};
use crate::rewrite::History;
use crate::schema::WorkflowNode;

const MANAGER: &str = "@n8n/n8n-nodes-langchain.memoryManager@1.1";

/// Matches and applies the chat-history idiom. Returns the match (with the
/// graph already rewritten), or `None` after reporting FC501.
pub(super) fn rewrite_history(
    graph: &mut LiveGraph,
    flow: &str,
    collector: &mut DiagnosticCollector,
) -> Option<History> {
    let idiom_only: Vec<WorkflowNode> = graph
        .live
        .values()
        .filter(|n| is_idiom_only_type(&registry_key(&n.r#type, n.type_version)))
        .cloned()
        .collect();

    // Nothing to do when the graph has no idiom-only nodes at all.
    if idiom_only.is_empty() {
        return None;
    }

    let managers: Vec<&WorkflowNode> = idiom_only
        .iter()
        .filter(|n| registry_key(&n.r#type, n.type_version) == MANAGER)
        .collect();
    if managers.is_empty() {
        // Without a memoryManager the idiom cannot exist (lab): flag each node.
        for node in &idiom_only {
            collector.report(
                Severity::Error,
                "FC501",
                flow,
                format!(
                    "{} is only supported inside the chat-history idiom",
                    registry_key(&node.r#type, node.type_version)
                ),
                Some(&node.name),
                None,
            );
        }
        return None;
    }

    let mut fail = |node: &str, message: String| -> Option<History> {
        collector.report(Severity::Error, "FC501", flow, message, Some(node), None);
        None
    };

    // The full pattern requires insert, load and delete managers.
    if managers.len() != 3 {
        let named = managers
            .get(managers.len().min(2))
            .map(|n| n.name.as_str())
            .unwrap_or("");
        return fail(
            named,
            format!(
                "the chat-history idiom needs exactly three memoryManager nodes (insert, load, delete), found {}",
                managers.len()
            ),
        );
    }
    let mut by_mode: std::collections::BTreeMap<String, WorkflowNode> = Default::default();
    for manager in &managers {
        let mode = manager
            .parameters
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("load")
            .to_string();
        if mode != "insert" && mode != "load" && mode != "delete" {
            return fail(
                &manager.name,
                format!("memoryManager mode '{mode}' does not fit the chat-history idiom"),
            );
        }
        if by_mode.contains_key(&mode) {
            return fail(
                &manager.name,
                format!(
                    "two memoryManager nodes with mode '{mode}' do not fit the chat-history idiom"
                ),
            );
        }
        by_mode.insert(mode, (*manager).clone());
    }
    for mode in ["insert", "load", "delete"] {
        if !by_mode.contains_key(mode) {
            return fail(
                &managers[0].name,
                format!("the chat-history idiom needs a memoryManager with mode '{mode}'"),
            );
        }
    }
    let insert = by_mode["insert"].clone();
    let load = by_mode["load"].clone();
    let delete_node = by_mode["delete"].clone();

    // insert: inserts each looped item as a message; must map $json.type/message.
    if insert
        .parameters
        .get("insertMode")
        .and_then(Value::as_str)
        .unwrap_or("insert")
        != "insert"
    {
        return fail(
            &insert.name,
            "the insert memoryManager must use insertMode 'insert'".into(),
        );
    }
    let insert_values = insert
        .parameters
        .get("messages")
        .and_then(Value::as_object)
        .and_then(|m| m.get("messageValues"))
        .and_then(Value::as_array);
    let insert_values = match insert_values {
        Some(values) if values.len() == 1 => values,
        _ => {
            return fail(
                &insert.name,
                "the insert memoryManager must have exactly one message".into(),
            );
        }
    };
    let inserted = insert_values[0].as_object();
    let inserted_ok = inserted.is_some_and(|item| {
        item.get("type").and_then(Value::as_str) == Some("={{ $json.type }}")
            && item.get("message").and_then(Value::as_str) == Some("={{ $json.message }}")
    });
    if !inserted_ok {
        return fail(
            &insert.name,
            "the insert memoryManager must map $json.type and $json.message".into(),
        );
    }

    // load: reads the memory back grouped (simplifyOutput and groupMessages).
    if !load
        .parameters
        .get("simplifyOutput")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        return fail(
            &load.name,
            "the load memoryManager must keep simplifyOutput on".into(),
        );
    }
    if load
        .parameters
        .get("options")
        .and_then(Value::as_object)
        .and_then(|o| o.get("groupMessages"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        return fail(
            &load.name,
            "the load memoryManager needs options.groupMessages".into(),
        );
    }

    // delete: clears everything (deleteMode "all").
    if delete_node
        .parameters
        .get("deleteMode")
        .and_then(Value::as_str)
        != Some("all")
    {
        return fail(
            &delete_node.name,
            "the delete memoryManager needs deleteMode 'all'".into(),
        );
    }

    // The three managers and the agent share one memoryBufferWindow.
    let memory_of = |manager: &WorkflowNode| -> Option<WorkflowNode> {
        let memories: Vec<&WorkflowNode> = graph
            .sub_nodes
            .get(&manager.name)
            .into_iter()
            .flatten()
            .filter(|s| s.kind == SubNodeKind::Memory)
            .map(|s| &s.node)
            .collect();
        (memories.len() == 1).then(|| memories[0].clone())
    };
    let Some(insert_memory) = memory_of(&insert) else {
        return fail(
            &insert.name,
            "the insert memoryManager needs exactly one memory".into(),
        );
    };
    if memory_of(&load).map(|m| m.name) != Some(insert_memory.name.clone()) {
        return fail(
            &load.name,
            "the load memoryManager must share the insert memoryManager's memory".into(),
        );
    }
    if memory_of(&delete_node).map(|m| m.name) != Some(insert_memory.name.clone()) {
        return fail(
            &delete_node.name,
            "the delete memoryManager must share the insert memoryManager's memory".into(),
        );
    }
    let memory = insert_memory;
    if registry_key(&memory.r#type, memory.type_version)
        != "@n8n/n8n-nodes-langchain.memoryBufferWindow@1.3"
    {
        return fail(
            &memory.name,
            format!(
                "the chat-history idiom needs a memoryBufferWindow memory, found {}",
                registry_key(&memory.r#type, memory.type_version)
            ),
        );
    }
    let Some(k) = memory
        .parameters
        .get("contextWindowLength")
        .and_then(Value::as_u64)
        .and_then(|k| u32::try_from(k).ok())
    else {
        return fail(
            &memory.name,
            "the memory's contextWindowLength must be a literal unsigned integer".into(),
        );
    };

    // The memory's consumers are exactly the three managers plus one agent.
    let manager_names: HashSet<&str> = [&insert.name, &load.name, &delete_node.name]
        .into_iter()
        .map(|s| s.as_str())
        .collect();
    let consumers: Vec<String> = graph
        .sub_nodes
        .iter()
        .filter(|(_, subs)| {
            subs.iter()
                .any(|s| s.kind == SubNodeKind::Memory && s.node.name == memory.name)
        })
        .map(|(root, _)| root.clone())
        .collect();
    if consumers.len() != 4 {
        return fail(
            &memory.name,
            format!(
                "the memory must be shared by the three memoryManager nodes and one agent, found {} consumers",
                consumers.len()
            ),
        );
    }
    let agent_name = consumers
        .iter()
        .find(|name| !manager_names.contains(name.as_str()));
    let Some(agent_name) = agent_name else {
        return fail(
            &memory.name,
            "the memory is not shared with an agent".into(),
        );
    };
    let Some(agent) = graph.live.get(agent_name) else {
        return fail(agent_name, "the memory is not shared with an agent".into());
    };
    if registry_key(&agent.r#type, agent.type_version) != "@n8n/n8n-nodes-langchain.agent@3" {
        return fail(
            agent_name,
            "the memory must be shared with an agent@3".into(),
        );
    }
    let agent = agent.clone();

    // The chain: agent → load → delete → the rest of the flow.
    let successors_of = |graph: &LiveGraph, name: &str, output: usize| -> Vec<String> {
        graph
            .edges
            .iter()
            .filter(|e| e.from == name && e.from_output == output)
            .map(|e| e.to.clone())
            .collect()
    };
    let predecessors_of = |graph: &LiveGraph, name: &str| -> Vec<String> {
        graph
            .edges
            .iter()
            .filter(|e| e.to == name)
            .map(|e| e.from.clone())
            .collect()
    };

    let after_agent = successors_of(graph, &agent.name, 0);
    if after_agent.len() != 1 || after_agent[0] != load.name {
        return fail(
            &load.name,
            "the agent must be followed by the load memoryManager".into(),
        );
    }
    let after_load = successors_of(graph, &load.name, 0);
    if after_load.len() != 1 || after_load[0] != delete_node.name {
        return fail(
            &delete_node.name,
            "the load memoryManager must be followed by the delete memoryManager".into(),
        );
    }

    // The If in front of the agent: one condition, `array empty`, on the input.
    let agent_predecessors: Vec<Option<WorkflowNode>> = predecessors_of(graph, &agent.name)
        .into_iter()
        .map(|name| graph.live.get(&name).cloned())
        .collect();
    let if_node = agent_predecessors
        .into_iter()
        .flatten()
        .find(|n| n.r#type == "n8n-nodes-base.if");
    let Some(if_node) = if_node else {
        return fail(
            &agent.name,
            "the chat-history idiom needs an If in front of the agent".into(),
        );
    };
    let if_predecessors = predecessors_of(graph, &if_node.name);
    if if_predecessors.len() != 1 {
        return fail(
            &if_node.name,
            "the If must have exactly one predecessor".into(),
        );
    }
    let predecessor = if_predecessors[0].clone();
    let conditions = if_node
        .parameters
        .get("conditions")
        .and_then(Value::as_object)
        .and_then(|c| c.get("conditions"))
        .and_then(Value::as_array);
    let conditions = match conditions {
        Some(conditions) if conditions.len() == 1 => conditions,
        _ => {
            return fail(
                &if_node.name,
                "the If must have exactly one condition".into(),
            );
        }
    };
    let condition = conditions[0].as_object();
    let operator_type = condition
        .and_then(|c| c.get("operator"))
        .and_then(Value::as_object)
        .and_then(|op| op.get("type"))
        .and_then(Value::as_str);
    let operator_operation = condition
        .and_then(|c| c.get("operator"))
        .and_then(Value::as_object)
        .and_then(|op| op.get("operation"))
        .and_then(Value::as_str);
    if operator_type != Some("array") || operator_operation != Some("empty") {
        return fail(
            &if_node.name,
            "the If condition must be 'array empty'".into(),
        );
    }
    let Some(input_expression) = condition
        .and_then(|c| c.get("leftValue"))
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return fail(&if_node.name, "the If's leftValue must be a string".into());
    };
    let on_true = successors_of(graph, &if_node.name, 0);
    if on_true.len() != 1 || on_true[0] != agent.name {
        return fail(
            &if_node.name,
            "the If's true branch must lead to the agent".into(),
        );
    }

    // The false branch: Set (the raw array) → Split Out → Loop Over Items.
    let on_false = successors_of(graph, &if_node.name, 1);
    if on_false.len() != 1 {
        return fail(
            &if_node.name,
            "the If's false branch must lead to one Set node".into(),
        );
    }
    let Some(set_node) = graph.live.get(&on_false[0]) else {
        return fail(
            &on_false[0],
            "the If's false branch must lead to a set@3.4 node".into(),
        );
    };
    if registry_key(&set_node.r#type, set_node.type_version) != "n8n-nodes-base.set@3.4" {
        return fail(
            &on_false[0],
            "the If's false branch must lead to a set@3.4 node".into(),
        );
    }
    let set_node = set_node.clone();
    if set_node
        .parameters
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("manual")
        != "manual"
    {
        return fail(&set_node.name, "the Set must use manual assignments".into());
    }
    let assignments: Vec<&Value> = set_node
        .parameters
        .get("assignments")
        .and_then(Value::as_object)
        .and_then(|a| a.get("assignments"))
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    if assignments.len() != 1 {
        return fail(
            &set_node.name,
            "the Set must have exactly one assignment".into(),
        );
    }
    let assignment = assignments[0].as_object();
    let assignment_type = assignment
        .and_then(|a| a.get("type"))
        .and_then(Value::as_str);
    let assignment_value = assignment
        .and_then(|a| a.get("value"))
        .and_then(Value::as_str);
    let assignment_name = assignment
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let assignment_ok = assignment_type == Some("array")
        && assignment_value == Some(input_expression.as_str())
        && assignment_name.is_some();
    if !assignment_ok {
        return fail(
            &set_node.name,
            "the Set must assign the If's expression as an array".into(),
        );
    }
    let assignment_name = assignment_name.expect("checked above");

    let after_set = successors_of(graph, &set_node.name, 0);
    if after_set.len() != 1 {
        return fail(
            &set_node.name,
            "the Set must be followed by the splitOut node".into(),
        );
    }
    let Some(split_out) = graph.live.get(&after_set[0]) else {
        return fail(
            &after_set[0],
            "the Set must be followed by a splitOut@1 node".into(),
        );
    };
    if registry_key(&split_out.r#type, split_out.type_version) != "n8n-nodes-base.splitOut@1" {
        return fail(
            &after_set[0],
            "the Set must be followed by a splitOut@1 node".into(),
        );
    }
    let split_out = split_out.clone();
    if split_out
        .parameters
        .get("fieldToSplitOut")
        .and_then(Value::as_str)
        != Some(&assignment_name)
    {
        return fail(
            &split_out.name,
            format!("the splitOut node must split the '{assignment_name}' field"),
        );
    }

    let after_split_out = successors_of(graph, &split_out.name, 0);
    if after_split_out.len() != 1 {
        return fail(
            &split_out.name,
            "the splitOut node must be followed by the loop".into(),
        );
    }
    let Some(loop_node) = graph.live.get(&after_split_out[0]) else {
        return fail(
            &after_split_out[0],
            "the splitOut node must be followed by a splitInBatches@3 node".into(),
        );
    };
    if registry_key(&loop_node.r#type, loop_node.type_version) != "n8n-nodes-base.splitInBatches@3"
    {
        return fail(
            &after_split_out[0],
            "the splitOut node must be followed by a splitInBatches@3 node".into(),
        );
    }
    let loop_node = loop_node.clone();
    let batch_size = loop_node
        .parameters
        .get("batchSize")
        .cloned()
        .unwrap_or_else(|| Value::from(1));
    let batch_is_one =
        batch_size == 1 || batch_size == "1" || batch_size == "=1" || batch_size == "={{ 1 }}";
    if !batch_is_one {
        return fail(&loop_node.name, "the loop must run with batchSize 1".into());
    }

    // Loop output 0 (done) → Aggregate → agent; output 1 (each item) → insert → loop.
    let done_target = successors_of(graph, &loop_node.name, 0);
    if done_target.len() != 1 {
        return fail(
            &loop_node.name,
            "the loop's done output must lead to one aggregate node".into(),
        );
    }
    let Some(aggregate) = graph.live.get(&done_target[0]) else {
        return fail(
            &done_target[0],
            "the loop's done output must lead to an aggregate@1 node".into(),
        );
    };
    if registry_key(&aggregate.r#type, aggregate.type_version) != "n8n-nodes-base.aggregate@1" {
        return fail(
            &done_target[0],
            "the loop's done output must lead to an aggregate@1 node".into(),
        );
    }
    let aggregate = aggregate.clone();
    if successors_of(graph, &aggregate.name, 0).join(",") != agent.name {
        return fail(
            &aggregate.name,
            "the aggregate node must lead to the agent".into(),
        );
    }
    if successors_of(graph, &loop_node.name, 1).join(",") != insert.name {
        return fail(
            &loop_node.name,
            "the loop's item output must lead to the insert memoryManager".into(),
        );
    }
    if predecessors_of(graph, &insert.name).join(",") != loop_node.name {
        return fail(
            &insert.name,
            "the insert memoryManager must be driven by the loop".into(),
        );
    }
    if successors_of(graph, &insert.name, 0).join(",") != loop_node.name {
        return fail(
            &insert.name,
            "the insert memoryManager must loop back to the loop".into(),
        );
    }

    // No other idiom-only node may be live.
    let removed = vec![
        if_node.name.clone(),
        set_node.name.clone(),
        split_out.name.clone(),
        loop_node.name.clone(),
        aggregate.name.clone(),
        insert.name.clone(),
    ];
    let kept: HashSet<&str> = [&load.name, &delete_node.name]
        .into_iter()
        .map(|s| s.as_str())
        .collect();
    for node in &idiom_only {
        if kept.contains(node.name.as_str()) || removed.contains(&node.name) {
            continue;
        }
        return fail(
            &node.name,
            format!(
                "{} does not fit the chat-history idiom",
                registry_key(&node.r#type, node.type_version)
            ),
        );
    }

    // Rewrite: drop the six loop nodes, wire the If's predecessor to the agent.
    let removed_set: HashSet<String> = removed.iter().cloned().collect();
    for name in &removed {
        graph.live.shift_remove(name);
        graph.ignored.insert(name.clone());
    }
    graph
        .edges
        .retain(|e| !removed_set.contains(&e.from) && !removed_set.contains(&e.to));
    graph.edges.push(Edge {
        from: predecessor,
        to: agent.name.clone(),
        from_output: 0,
        to_input: 0,
    });

    // FC304 (info): a later expression reading a removed node gets a
    // representative output; nothing in the flows reads one today.
    for node in graph.live.values() {
        for_each_expression(
            &Value::Object(node.parameters.clone()),
            &mut |param, code| {
                for r#ref in analyze_code(code).refs {
                    if removed_set.contains(&r#ref.name) {
                        collector.report(
                        Severity::Info,
                        "FC304",
                        flow,
                        format!(
                            "the chat-history idiom removed node '{}'; reads resolve to a representative output",
                            r#ref.name
                        ),
                        Some(&node.name),
                        param,
                    );
                    }
                }
            },
            "",
        );
    }

    Some(History {
        agent: agent.name,
        load: load.name,
        delete: delete_node.name,
        if_node: if_node.name,
        k,
        input_expression,
        removed,
    })
}

/// Walks a parameter tree and visits every code chunk of every expression.
fn for_each_expression(value: &Value, visit: &mut impl FnMut(Option<&str>, &str), path: &str) {
    match value {
        Value::String(text) if text.starts_with('=') => {
            let Some(chunks) = split_parameter_value(value) else {
                return;
            };
            let _ = text;
            for chunk in chunks {
                if chunk.is_code() {
                    visit(
                        if path.is_empty() { None } else { Some(path) },
                        chunk.text(),
                    );
                }
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                for_each_expression(item, visit, &format!("{path}[{i}]"));
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                let child_path = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                for_each_expression(v, visit, &child_path);
            }
        }
        _ => {}
    }
}
