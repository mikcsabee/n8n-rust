mod history;

use crate::{
    DiagnosticCollector, Severity,
    frontend::{prune::LiveGraph, registry::is_idiom_only_type},
};

pub struct History {
    pub agent: String,
    pub input_expression: String,
    pub if_node: String,
    pub k: u32,
    pub removed: Vec<String>,
    pub load: String,
    pub delete: String,
}
pub trait GraphRewrite {
    fn rewrite(
        &self,
        graph: &mut LiveGraph,
        slug: &str,
        diagnostics: &mut DiagnosticCollector,
    ) -> Option<History>;
}
pub fn apply(
    extension: Option<&dyn GraphRewrite>,
    graph: &mut LiveGraph,
    slug: &str,
    diagnostics: &mut DiagnosticCollector,
) -> Option<History> {
    if extension.is_none() {
        return history::rewrite_history(graph, slug, diagnostics);
    }
    let history = extension.and_then(|e| e.rewrite(graph, slug, diagnostics));
    for node in graph.live.values() {
        if is_idiom_only_type(&node.registry_key())
            && !history.as_ref().is_some_and(|h| {
                node.r#type == "@n8n/n8n-nodes-langchain.memoryManager"
                    && (node.name == h.load || node.name == h.delete)
            })
        {
            diagnostics.report(
                Severity::Error,
                "FC501",
                slug,
                "Node requires a graph rewrite extension".to_string(),
                Some(&node.name),
                None,
            );
        }
    }
    history
}
