//! Normalization: deep-merge the registry defaults under each live node's
//! parameters (collections like `options` merge; arrays replace) and hand
//! every consumer one frozen copy.

use indexmap::IndexMap;
use serde_json::Value;

use crate::frontend::prune::LiveGraph;
use crate::frontend::registry::lookup;
use crate::frontend::validate::merge_defaults;
use crate::schema::WorkflowNode;

/// Normalized parameters by node name (live and sub nodes only).
pub type Parameters = IndexMap<String, serde_json::Map<String, Value>>;

/// Normalizes every live node's parameters. Nodes whose type isn't in the
/// registry are left as-is (validation reported FC201 already).
pub fn normalize_graph(graph: &LiveGraph) -> Parameters {
    let mut parameters = IndexMap::new();
    let normalize = |node: &WorkflowNode, parameters: &mut Parameters| match lookup(
        &node.r#type,
        node.type_version,
    ) {
        Some(entry) => {
            let merged = merge_defaults(&node.parameters, &entry.defaults);
            parameters.insert(node.name.clone(), merged);
        }
        None => {
            parameters.insert(node.name.clone(), node.parameters.clone());
        }
    };
    for node in graph.live.values() {
        normalize(node, &mut parameters);
    }
    // Sub-nodes too: the lint reads model/memory/parser parameters.
    for subs in graph.sub_nodes.values() {
        for sub in subs {
            normalize(&sub.node, &mut parameters);
        }
    }
    parameters
}

/// Satisfies the unused-import lint when Value is only used in doc position.
#[allow(dead_code)]
fn _value_used(_: Value) {}
