//! The node-attributed error type every flow reports failures through.

/// A flow failure attributed to the n8n node it happened in, so error
/// reporting names the same node the flow originally did (and the
/// conformance recordings assert).
#[derive(Debug)]
pub struct FlowError {
    pub flow: &'static str,
    pub node: &'static str,
    pub source: Box<dyn std::error::Error + Send + Sync + 'static>,
}

impl FlowError {
    /// A failure the original runtime raised outside any node (input
    /// preparation, result validation) — reported with an empty node name so
    /// the Display has no node clause.
    pub fn flow_level(
        flow: &'static str,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self {
            flow,
            node: "",
            source: source.into(),
        }
    }
}

impl std::fmt::Display for FlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.node.is_empty() {
            write!(f, "{}: {}", self.flow, self.source)
        } else {
            write!(f, "{}: node '{}': {}", self.flow, self.node, self.source)
        }
    }
}

impl std::error::Error for FlowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// Wraps any error into a [`FlowError`] at a node:
/// `err.at("parcel", "Parse")`.
pub trait FlowErrorAt<T> {
    fn at(self, flow: &'static str, node: &'static str) -> Result<T, FlowError>;
}

impl<T, E> FlowErrorAt<T> for Result<T, E>
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn at(self, flow: &'static str, node: &'static str) -> Result<T, FlowError> {
        self.map_err(|source| FlowError {
            flow,
            node,
            source: Box::new(source),
        })
    }
}

/// A simple message error, so `.at()` has something to wrap for the runtime's
/// `throw new Error(…)` sites.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MessageError(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    fn fail() -> Result<(), MessageError> {
        Err(MessageError("nope".to_string()))
    }

    #[test]
    fn flow_error_display_names_the_node() {
        let error = fail().at("parcel", "Parse").expect_err("wrapped");
        assert_eq!(error.to_string(), "parcel: node 'Parse': nope");
    }

    #[test]
    fn flow_level_error_has_no_node_clause() {
        let error = FlowError::flow_level("parcel", MessageError("bad input".to_string()));
        assert_eq!(error.to_string(), "parcel: bad input");
    }
}
