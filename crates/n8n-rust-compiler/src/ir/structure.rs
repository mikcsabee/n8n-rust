//! DAG analysis of the pruned live graph: reachability from Inputs, output
//! cardinality checks (FC210), If branch targets, join detection (nodes
//! with more than one incoming edge) and cycle detection (FC502/FC503).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::diagnostics::{DiagnosticCollector, Severity};
use crate::frontend::prune::{Edge, LiveGraph};

/// The structure the lowering walks: covered nodes, per-node incoming
/// counts, the join names, and the branch targets keyed
/// `from#fromOutput`.
pub struct Structure {
    pub covered: BTreeSet<String>,
    pub incoming: BTreeMap<String, usize>,
    pub joins: BTreeSet<String>,
    edge_targets: BTreeMap<(String, usize), String>,
}

impl Structure {
    /// The single successor of `node`'s `output`, if it has one.
    pub fn target(&self, node: &str, output: usize) -> Option<&str> {
        self.edge_targets
            .get(&(node.to_string(), output))
            .map(String::as_str)
    }
}

const IS_IF: &str = "n8n-nodes-base.if";

/// Checks that the live graph reachable from `Inputs` is a DAG of
/// single-successor chains, If splits and join continuations. Returns
/// `None` after reporting errors.
pub fn analyze_structure(
    graph: &LiveGraph,
    flow: &str,
    collector: &mut DiagnosticCollector,
) -> Option<Structure> {
    let start = graph.inputs_node.name.clone();
    let mut outgoing: BTreeMap<&str, Vec<&Edge>> = BTreeMap::new();
    for edge in &graph.edges {
        outgoing.entry(edge.from.as_str()).or_default().push(edge);
    }

    // Reachability from Inputs.
    let mut covered: BTreeSet<String> = BTreeSet::from([start.clone()]);
    let mut queue: VecDeque<String> = VecDeque::from([start.clone()]);
    while let Some(current) = queue.pop_front() {
        for edge in outgoing.get(current.as_str()).into_iter().flatten() {
            if !covered.contains(&edge.to) {
                covered.insert(edge.to.clone());
                queue.push_back(edge.to.clone());
            }
        }
    }

    let mut ok = true;
    let mut incoming: BTreeMap<String, usize> = BTreeMap::new();
    for name in &covered {
        let Some(node) = graph.live.get(name) else {
            continue;
        };
        let edges = outgoing.get(name.as_str()).cloned().unwrap_or_default();
        let mut outputs: BTreeMap<usize, usize> = BTreeMap::new();
        for edge in &edges {
            *outputs.entry(edge.from_output).or_insert(0) += 1;
            *incoming.entry(edge.to.clone()).or_insert(0) += 1;
        }
        let allowed: &[usize] = if node.r#type == IS_IF { &[0, 1] } else { &[0] };
        for (output, count) in &outputs {
            if !allowed.contains(output) {
                ok = false;
                collector.report(
                    Severity::Error,
                    "FC210",
                    flow,
                    format!("output {output} is not supported by this node type"),
                    Some(name),
                    None,
                );
            }
            if *count > 1 {
                ok = false;
                collector.report(
                    Severity::Error,
                    "FC210",
                    flow,
                    format!("output {output} fans out to {count} nodes"),
                    Some(name),
                    None,
                );
            }
        }
        if node.r#type == IS_IF && (!outputs.contains_key(&0) || !outputs.contains_key(&1)) {
            ok = false;
            collector.report(
                Severity::Error,
                "FC504",
                flow,
                "If node has an output with no target",
                Some(name),
                None,
            );
        }
    }

    let joins: BTreeSet<String> = incoming
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(name, _)| name.clone())
        .collect();

    // Cycle detection: a white/gray/black DFS from Inputs.
    #[derive(Clone, Copy, PartialEq)]
    enum Color {
        Gray,
        Black,
    }
    let mut color: BTreeMap<String, Color> = BTreeMap::new();
    fn visit(
        name: &str,
        outgoing: &BTreeMap<&str, Vec<&Edge>>,
        color: &mut BTreeMap<String, Color>,
        joins: &BTreeSet<String>,
        flow: &str,
        collector: &mut DiagnosticCollector,
        ok: &mut bool,
    ) {
        color.insert(name.to_string(), Color::Gray);
        for edge in outgoing.get(name).into_iter().flatten() {
            match color.get(&edge.to) {
                Some(Color::Gray) => {
                    *ok = false;
                    let (code, message) = if joins.contains(&edge.to) {
                        (
                            "FC503",
                            format!("join '{}' is reachable from its own continuation", edge.to),
                        )
                    } else {
                        ("FC502", format!("cycle through '{}'", edge.to))
                    };
                    collector.report(Severity::Error, code, flow, message, Some(&edge.to), None);
                }
                None => visit(&edge.to, outgoing, color, joins, flow, collector, ok),
                Some(Color::Black) => {}
            }
        }
        color.insert(name.to_string(), Color::Black);
    }
    visit(
        &start, &outgoing, &mut color, &joins, flow, collector, &mut ok,
    );

    for name in graph.live.keys() {
        // The trigger and the chain into Inputs precede the
        // compiled entry, so they are live without being reachable from it.
        if *name == graph.entry.name
            || graph.entry_chain.contains(name.as_str())
            || covered.contains(name)
        {
            continue;
        }
        ok = false;
        collector.report(
            Severity::Error,
            "FC210",
            flow,
            "node is not reachable from Inputs",
            Some(name),
            None,
        );
    }

    if !ok {
        return None;
    }

    let mut edge_targets: BTreeMap<(String, usize), String> = BTreeMap::new();
    for edge in &graph.edges {
        if covered.contains(&edge.from) {
            edge_targets.insert((edge.from.clone(), edge.from_output), edge.to.clone());
        }
    }

    Some(Structure {
        covered,
        incoming,
        joins,
        edge_targets,
    })
}
