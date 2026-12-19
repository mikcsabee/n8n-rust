//! Prune to the live graph.
//!
//! Entry: exactly one manualTrigger whose single target is a set@3.4 with
//! mode "raw", named "Inputs". Live: BFS over `main` from the entry.
//! Sub-nodes (ai_languageModel / ai_memory / ai_outputParser) are live when
//! connected to a live root. Everything else is ignored and never inspected
//! again — no diagnostics, ever.

use std::collections::{BTreeSet, VecDeque};

use indexmap::IndexMap;

use crate::diagnostics::{Diagnostic, Severity};
use serde_json::Value;

use crate::schema::{Connections, Workflow, WorkflowNode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubNodeKind {
    Model,
    Memory,
    OutputParser,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub from_output: usize,
    pub to_input: usize,
}

/// A sub-node attached to a live root via an ai_* connection.
#[derive(Debug, Clone)]
pub struct SubNode {
    pub kind: SubNodeKind,
    pub node: WorkflowNode,
}

/// The pruned graph: entry/inputs nodes, the live set (insertion-ordered,
/// so diagnostics and lowering see a stable order), edges, and the ignored
/// node names (never read again after pruning).
#[derive(Debug, Clone)]
pub struct LiveGraph {
    pub entry: WorkflowNode,
    pub inputs_node: WorkflowNode,
    /// The single-successor chain between the trigger and Inputs. Those nodes are live but precede the
    /// compiled entry, so nothing reachable from Inputs can ever reach
    /// them.
    pub entry_chain: BTreeSet<String>,
    pub live: IndexMap<String, WorkflowNode>,
    pub sub_nodes: IndexMap<String, Vec<SubNode>>,
    pub edges: Vec<Edge>,
    pub ignored: BTreeSet<String>,
}

/// Every outgoing connection of `node`, flattened. n8n's
/// `connections[from][connType][outputIndex][targetIndex]` shape tolerates
/// nulls in the target arrays; they are skipped.
pub(crate) fn flatten_targets(
    connections: &Connections,
    node: &str,
) -> Vec<(String, RawTarget, usize)> {
    let mut out = Vec::new();
    let Some(by_node) = connections.get(node) else {
        return out;
    };
    let Some(by_conn_type) = by_node.as_object() else {
        return out;
    };
    for (conn_type, outputs) in by_conn_type {
        let Some(outputs_list) = outputs.as_array() else {
            continue;
        };
        for (from_output, targets) in outputs_list.iter().enumerate() {
            let Some(targets) = targets.as_array() else {
                continue;
            };
            for target in targets {
                let Some(target) = target.as_object() else {
                    continue;
                };
                let (Some(node), Some(ty), Some(index)) = (
                    target.get("node").and_then(Value::as_str),
                    target.get("type").and_then(Value::as_str),
                    target.get("index").and_then(Value::as_f64),
                ) else {
                    continue;
                };
                let _ = ty;
                out.push((
                    conn_type.clone(),
                    RawTarget {
                        node: node.to_string(),
                        index: index as usize,
                    },
                    from_output,
                ));
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub(crate) struct RawTarget {
    pub node: String,
    pub index: usize,
}

/// The failure payload of [`prune`]: FC110/FC111/FC112 entry-shape
/// diagnostics.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PruneError {
    pub message: String,
    pub diagnostics: Vec<Diagnostic>,
}

fn prune_error(message: String, diagnostics: Vec<Diagnostic>) -> PruneError {
    PruneError {
        message,
        diagnostics,
    }
}

/// Prunes the workflow to its live graph. Raises FC110/FC111/FC112 when the
/// entry shape is wrong; those are the only diagnostics pruning can
/// produce.
///
/// Entry shape: exactly one manualTrigger (FC110) whose main output has
/// exactly one target (FC111). Following the single-successor `main` chain
/// from that target, a set@3.4 node with `mode: "raw"` named "Inputs" must
/// be reached (FC112). Intermediate nodes are allowed.
pub fn prune(workflow: &Workflow, flow: &str) -> Result<LiveGraph, PruneError> {
    let nodes: IndexMap<String, WorkflowNode> = workflow
        .nodes
        .iter()
        .map(|n| (n.name.clone(), n.clone()))
        .collect();
    let connections = &workflow.connections;

    let main_targets_of = |name: &str| -> Vec<RawTarget> {
        flatten_targets(connections, name)
            .into_iter()
            .filter(|(conn_type, _, _)| conn_type == "main")
            .map(|(_, target, _)| target)
            .collect()
    };

    // --- Entry shape -------------------------------------------------------
    let triggers: Vec<&WorkflowNode> = workflow
        .nodes
        .iter()
        .filter(|n| n.r#type == "n8n-nodes-base.manualTrigger")
        .collect();

    if triggers.len() != 1 {
        return Err(prune_error(
            format!("Cannot prune flow '{flow}'"),
            vec![Diagnostic {
                severity: Severity::Error,
                code: "FC110".to_string(),
                flow: flow.to_string(),
                node: None,
                param: None,
                message: format!(
                    "expected exactly one n8n-nodes-base.manualTrigger, found {}",
                    triggers.len()
                ),
            }],
        ));
    }
    let entry = triggers[0].clone();

    let first_targets = main_targets_of(&entry.name);
    if first_targets.len() != 1 {
        return Err(prune_error(
            format!("Cannot prune flow '{flow}'"),
            vec![Diagnostic {
                severity: Severity::Error,
                code: "FC111".to_string(),
                flow: flow.to_string(),
                node: None,
                param: None,
                message: format!(
                    "the manualTrigger must have exactly one target, found {}",
                    first_targets.len()
                ),
            }],
        ));
    }

    // Walk the single-successor main chain until the Inputs node is reached.
    let is_inputs = |n: Option<&WorkflowNode>| -> bool {
        n.map(|n| {
            n.r#type == "n8n-nodes-base.set"
                && n.type_version == 3.4
                && n.parameters.get("mode").and_then(Value::as_str) == Some("raw")
                && n.name == "Inputs"
        })
        .unwrap_or(false)
    };

    let mut inputs_node: Option<WorkflowNode> = None;
    let mut entry_chain: BTreeSet<String> = BTreeSet::new();
    let mut cursor = nodes.get(&first_targets[0].node).cloned();
    for _hop in 0..=workflow.nodes.len() {
        let Some(current) = cursor else { break };
        if is_inputs(Some(&current)) {
            inputs_node = Some(current);
            break;
        }
        entry_chain.insert(current.name.clone());
        let next = main_targets_of(&current.name);
        if next.len() != 1 {
            break;
        }
        let next_node = nodes.get(&next[0].node).cloned();
        if next_node.is_none() || next_node.as_ref().is_some_and(|n| n.name == current.name) {
            break;
        }
        cursor = next_node;
    }

    let inputs_node = match inputs_node {
        Some(node) => node,
        None => {
            return Err(prune_error(
                format!("Cannot prune flow '{flow}'"),
                vec![Diagnostic {
                    severity: Severity::Error,
                    code: "FC112".to_string(),
                    flow: flow.to_string(),
                    node: Some(first_targets[0].node.clone()),
                    param: None,
                    message: format!(
                        "following the main chain from the manualTrigger, no set@3.4 with mode \"raw\" named \"Inputs\" was found (first target: '{}')",
                        first_targets[0].node
                    ),
                }],
            ));
        }
    };

    // --- BFS over main edges from the entry --------------------------------
    let mut live: IndexMap<String, WorkflowNode> = IndexMap::new();
    live.insert(entry.name.clone(), entry.clone());
    let mut sub_nodes: IndexMap<String, Vec<SubNode>> = IndexMap::new();
    let mut edges: Vec<Edge> = Vec::new();

    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(entry.name.clone());
    let mut main_adjacency: IndexMap<String, Vec<(usize, String, usize)>> = IndexMap::new();
    for node in &workflow.nodes {
        main_adjacency.insert(
            node.name.clone(),
            flatten_targets(connections, &node.name)
                .into_iter()
                .filter(|(conn_type, _, _)| conn_type == "main")
                .map(|(_, target, from_output)| (from_output, target.node.clone(), target.index))
                .collect(),
        );
    }

    while let Some(current) = queue.pop_front() {
        let Some(adjacent) = main_adjacency.get(&current) else {
            continue;
        };
        for (from_output, to, to_input) in adjacent {
            if !nodes.contains_key(to) || to == &current {
                continue;
            }
            edges.push(Edge {
                from: current.clone(),
                to: to.clone(),
                from_output: *from_output,
                to_input: *to_input,
            });
            if !live.contains_key(to) {
                let node = nodes.get(to).expect("checked above");
                live.insert(to.clone(), node.clone());
                queue.push_back(to.clone());
            }
        }
    }

    // Sub-node edges point from the sub-node to its root (n8n stores them that way).
    for node in &workflow.nodes {
        for (conn_type, target, _) in flatten_targets(connections, &node.name) {
            let Some(kind) = sub_node_kind(&conn_type) else {
                continue;
            };
            if !live.contains_key(&target.node) {
                continue;
            }
            let list = sub_nodes.entry(target.node.clone()).or_default();
            if !list.iter().any(|s| s.node.name == node.name) {
                list.push(SubNode {
                    kind,
                    node: node.clone(),
                });
            }
        }
    }

    let live_names: BTreeSet<&str> = live.keys().map(String::as_str).collect();
    let sub_node_names: BTreeSet<&str> = sub_nodes
        .values()
        .flat_map(|list| list.iter().map(|s| s.node.name.as_str()))
        .collect();
    let ignored = workflow
        .nodes
        .iter()
        .map(|n| n.name.clone())
        .filter(|name| {
            !live_names.contains(name.as_str()) && !sub_node_names.contains(name.as_str())
        })
        .collect::<BTreeSet<_>>();

    Ok(LiveGraph {
        entry,
        inputs_node,
        entry_chain,
        live,
        sub_nodes,
        edges,
        ignored,
    })
}

fn sub_node_kind(conn_type: &str) -> Option<SubNodeKind> {
    match conn_type {
        "ai_languageModel" => Some(SubNodeKind::Model),
        "ai_memory" => Some(SubNodeKind::Memory),
        "ai_outputParser" => Some(SubNodeKind::OutputParser),
        _ => None,
    }
}
