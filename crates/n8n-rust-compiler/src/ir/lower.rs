//! Lowering: the structured live graph → `FlowIr`. Each supported
//! `type@version` becomes a `NodeOp`; expressions translate through the
//! B5 subset. Failures report the compiler's codes (FC206, FC207, FC210)
//! and mark the lowering failed.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::diagnostics::{DiagnosticCollector, Severity};
use crate::emit::identifiers::IdentifierAllocator;
use crate::expr::translate::Unsupported;
use crate::expr::translate::{translate_code, translate_value};
use crate::frontend::prune::{LiveGraph, SubNodeKind};
use crate::frontend::registry::registry_key;
use crate::ir::structure::Structure;
use crate::ir::{
    Block, ChainMessage, Condition, Expr, Filter, FlowIr, HistorySpec, JoinIr, JsExpr, NodeOp,
    ParserSpec, SetField, Stmt, SubNodeIr, SubSpec, ValueRef, Var,
};
use crate::rewrite::History;
use crate::schema::WorkflowNode;

/// An agent's (model, memory, parser) sub-nodes, when they pass the
/// cardinality checks: None = the agent had no sub-nodes at all.
type AgentSubNodes = Option<Option<(WorkflowNode, Option<WorkflowNode>, Option<WorkflowNode>)>>;

/// The lowering of one flow: sub-node specs, the entry chain and the join
/// functions. `failed` flips on the first (and every) error reported.
pub struct Lowering<'a> {
    flow: &'a str,
    collector: &'a mut DiagnosticCollector,
    graph: &'a LiveGraph,
    params: &'a crate::frontend::normalize::Parameters,
    structure: &'a Structure,
    idiom: Option<&'a History>,
    /// The sub-node specs, keyed by node name.
    sub_specs: Vec<SubNodeIr>,
    failed: bool,
}

impl<'a> Lowering<'a> {
    pub fn new(
        flow: &'a str,
        graph: &'a LiveGraph,
        params: &'a crate::frontend::normalize::Parameters,
        structure: &'a Structure,
        idiom: Option<&'a History>,
        collector: &'a mut DiagnosticCollector,
    ) -> Self {
        Self {
            flow,
            collector,
            graph,
            params,
            structure,
            idiom,
            sub_specs: Vec::new(),
            failed: false,
        }
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    fn fail(&mut self, code: &str, node: &str, message: String, param: Option<&str>) {
        self.collector
            .report(Severity::Error, code, self.flow, message, Some(node), param);
        self.failed = true;
    }

    fn params_of(&self, node: &str) -> Map<String, Value> {
        self.params.get(node).cloned().unwrap_or_default()
    }

    /// Translates one parameter value, reporting FC306 with the node/param.
    fn expr(&mut self, value: &Value, node: &str, param: &str) -> Expr {
        match translate_value(value) {
            Ok(expr) => expr,
            Err(Unsupported { construct }) => {
                self.fail(
                    "FC306",
                    node,
                    format!("expression is not supported by the Rust backend: {construct}"),
                    Some(param),
                );
                Expr::Failed
            }
        }
    }

    /// Same as [`Self::expr`], for code chunks parsed directly.
    fn code_expr(&mut self, code: &str, node: &str, param: &str) -> Expr {
        match translate_code(code) {
            Ok(js) => Expr::Js { expr: js },
            Err(Unsupported { construct }) => {
                self.fail(
                    "FC306",
                    node,
                    format!("expression is not supported by the Rust backend: {construct}"),
                    Some(param),
                );
                Expr::Failed
            }
        }
    }

    /// Compiles every sub-node spec once (models, memories, parsers).
    pub fn lower_sub_nodes(&mut self) {
        let roots: Vec<String> = self.graph.sub_nodes.keys().cloned().collect();
        for root in roots {
            let subs = self
                .graph
                .sub_nodes
                .get(&root)
                .expect("collected above")
                .clone();
            for sub in subs {
                if self.sub_specs.iter().any(|s| s.name == sub.node.name) {
                    continue;
                }
                if let Some(spec) = self.sub_node_spec(sub.kind, &sub.node) {
                    self.sub_specs.push(SubNodeIr {
                        name: sub.node.name.clone(),
                        kind: sub.kind,
                        spec,
                    });
                }
            }
        }
    }

    /// The spec of one sub-node, or None after reporting why not.
    fn sub_node_spec(&mut self, kind: SubNodeKind, node: &WorkflowNode) -> Option<SubSpec> {
        let key = registry_key(&node.r#type, node.type_version);
        let p = self.params_of(&node.name);
        match (kind, key.as_str()) {
            (SubNodeKind::Model, "@n8n/n8n-nodes-langchain.lmChatOpenRouter@1") => {
                let model = self.expr(p.get("model").unwrap_or(&Value::Null), &node.name, "model");
                let mut options = Vec::new();
                if let Some(opts) = p.get("options").and_then(Value::as_object) {
                    for (key, value) in opts {
                        options.push((
                            key.clone(),
                            self.expr(value, &node.name, &format!("options.{key}")),
                        ));
                    }
                }
                Some(SubSpec::ChatModel {
                    model: Box::new(model),
                    options,
                })
            }
            (SubNodeKind::Memory, "@n8n/n8n-nodes-langchain.memoryBufferWindow@1.3") => {
                let session_key = self.expr(
                    p.get("sessionKey").unwrap_or(&Value::Null),
                    &node.name,
                    "sessionKey",
                );
                let k = p
                    .get("contextWindowLength")
                    .and_then(Value::as_f64)
                    .unwrap_or(5.0) as u32;
                Some(SubSpec::WindowMemory {
                    session_key: Box::new(session_key),
                    k,
                })
            }
            (SubNodeKind::OutputParser, "@n8n/n8n-nodes-langchain.outputParserStructured@1.3") => {
                match parser_spec(&p, node.type_version) {
                    Ok(spec) => Some(SubSpec::Parser { schema: spec }),
                    Err(message) => {
                        self.fail(
                            "FC207",
                            &node.name,
                            format!("output parser schema could not be compiled: {message}"),
                            None,
                        );
                        None
                    }
                }
            }
            _ => {
                self.fail(
                    "FC210",
                    &node.name,
                    format!(
                        "sub-node {} is not supported by the compiled subset",
                        registry_key(&node.r#type, node.type_version)
                    ),
                    None,
                );
                None
            }
        }
    }

    /// The `NodeOp` of one live node, or None after reporting why not.
    fn node_op(&mut self, node: &WorkflowNode) -> Option<NodeOp> {
        let key = registry_key(&node.r#type, node.type_version);
        let p = self.params_of(&node.name);
        match key.as_str() {
            "n8n-nodes-base.set@3.4" => self.set_op(node, &p),
            "n8n-nodes-base.merge@3.2" => {
                if self
                    .structure
                    .incoming
                    .get(&node.name)
                    .copied()
                    .unwrap_or(0)
                    > 1
                {
                    self.fail(
                        "FC210",
                        &node.name,
                        "merge with more than one input is not supported by the compiled subset"
                            .to_string(),
                        None,
                    );
                    return None;
                }
                Some(NodeOp::Passthrough)
            }
            "n8n-nodes-base.crypto@1" => Some(NodeOp::Uuid {
                field: p
                    .get("dataPropertyName")
                    .and_then(Value::as_str)
                    .unwrap_or("data")
                    .to_string(),
            }),
            "n8n-nodes-base.mdprompt@1" => {
                if p.get("mode").and_then(Value::as_str).unwrap_or("load") == "load" {
                    Some(NodeOp::LoadPrompts {
                        file: Box::new(self.expr(
                            p.get("filePath").unwrap_or(&Value::Null),
                            &node.name,
                            "filePath",
                        )),
                    })
                } else {
                    let template = self.expr(
                        p.get("prompt").unwrap_or(&Value::Null),
                        &node.name,
                        "prompt",
                    );
                    let mut vars = Vec::new();
                    let array = p
                        .get("variables")
                        .and_then(Value::as_object)
                        .and_then(|v| v.get("array"))
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    for (i, item) in array.iter().enumerate() {
                        let key = item.get("key").and_then(Value::as_str).unwrap_or_default();
                        vars.push(Var {
                            key: key.to_string(),
                            value: Box::new(self.expr(
                                item.get("value").unwrap_or(&Value::Null),
                                &node.name,
                                &format!("variables.array[{i}].value"),
                            )),
                        });
                    }
                    Some(NodeOp::MdCompile {
                        template: Box::new(template),
                        vars,
                    })
                }
            }
            "n8n-nodes-base.callback@1" => Some(NodeOp::Callback),
            "n8n-nodes-base.openRouterDecision@1" => {
                let mut options = Vec::new();
                if let Some(opts) = p.get("options").and_then(Value::as_object) {
                    for (key, value) in opts {
                        options.push((
                            key.clone(),
                            self.expr(value, &node.name, &format!("options.{key}")),
                        ));
                    }
                }
                Some(NodeOp::Decision {
                    model: Box::new(self.expr(
                        p.get("model").unwrap_or(&Value::Null),
                        &node.name,
                        "model",
                    )),
                    state: Box::new(self.expr(
                        p.get("state").unwrap_or(&Value::Null),
                        &node.name,
                        "state",
                    )),
                    questions: Box::new(self.expr(
                        p.get("questions").unwrap_or(&Value::Null),
                        &node.name,
                        "questions",
                    )),
                    options,
                })
            }
            "@n8n/n8n-nodes-langchain.agent@3" => self.agent_op(node, &p),
            "@n8n/n8n-nodes-langchain.chainLlm@1.7" => self.chain_op(node, &p),
            "n8n-nodes-base.booleanParse@1" => Some(NodeOp::BooleanParse {
                value: Box::new(Expr::Js {
                    expr: JsExpr::InputItem { path: Vec::new() },
                }),
            }),
            "n8n-nodes-base.httpRequest@4.3" => self.http_op(node, &p),
            "@n8n/n8n-nodes-langchain.memoryManager@1.1" => self.memory_manager_op(node),
            other => {
                self.fail(
                    "FC210",
                    &node.name,
                    format!("node type {other} is not supported by the compiled subset"),
                    None,
                );
                None
            }
        }
    }

    /// set@3.4: raw mode or manual assignments.
    fn set_op(&mut self, node: &WorkflowNode, p: &Map<String, Value>) -> Option<NodeOp> {
        if p.get("mode").and_then(Value::as_str) == Some("raw") {
            let json_output = p.get("jsonOutput").unwrap_or(&Value::Null);
            if !json_output.as_str().is_some_and(|s| s.starts_with('=')) {
                // A literal: must parse as a JSON object (FC206 otherwise).
                let parsed = parse_literal_object(json_output);
                let Some(parsed) = parsed else {
                    self.fail(
                        "FC206",
                        &node.name,
                        "jsonOutput is not a JSON object".to_string(),
                        Some("jsonOutput"),
                    );
                    return None;
                };
                return Some(NodeOp::SetRaw {
                    value: Box::new(Expr::Lit { value: parsed }),
                });
            }
            return Some(NodeOp::SetRaw {
                value: Box::new(self.expr(json_output, &node.name, "jsonOutput")),
            });
        }
        // Manual mode: the include/ignoreConversionErrors options must be
        // the defaults the compiled subset supports.
        if p.get("includeOtherFields").and_then(Value::as_bool) != Some(false)
            || p.get("options")
                .and_then(Value::as_object)
                .and_then(|o| o.get("ignoreConversionErrors"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            self.fail(
                "FC210",
                &node.name,
                "set options other than the defaults are not supported by the compiled subset"
                    .to_string(),
                None,
            );
            return None;
        }
        let mut fields = Vec::new();
        let assignments = p
            .get("assignments")
            .and_then(Value::as_object)
            .and_then(|a| a.get("assignments"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (i, assignment) in assignments.iter().enumerate() {
            let name = assignment
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if name.contains(['.', '[', ']']) {
                self.fail(
                    "FC210",
                    &node.name,
                    format!(
                        "dot-notation field name '{name}' is not supported in the compiled subset"
                    ),
                    None,
                );
                return None;
            }
            fields.push(SetField {
                name: name.to_string(),
                ty: assignment
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("string")
                    .to_string(),
                value: Box::new(self.expr(
                    assignment.get("value").unwrap_or(&Value::Null),
                    &node.name,
                    &format!("assignments.assignments[{i}].value"),
                )),
            });
        }
        Some(NodeOp::SetFields { fields })
    }

    /// agent@3: its model/memory/parser sub-nodes plus the text and system
    /// message.
    fn agent_op(&mut self, node: &WorkflowNode, p: &Map<String, Value>) -> Option<NodeOp> {
        let (model, memory, parser) = self.agent_sub_nodes(node)??;
        let history = match self.idiom {
            Some(idiom) if idiom.agent == node.name => {
                let source = self.code_expr(
                    &strip_expression(&idiom.input_expression),
                    &idiom.if_node,
                    "conditions.conditions[0].leftValue",
                );
                Some(HistorySpec {
                    source: Box::new(source),
                    k: idiom.k,
                    removed: idiom.removed.clone(),
                })
            }
            _ => None,
        };
        let text = self.expr(p.get("text").unwrap_or(&Value::Null), &node.name, "text");
        let system = p
            .get("options")
            .and_then(Value::as_object)
            .and_then(|o| o.get("systemMessage"))
            .map(|system| Box::new(self.expr(system, &node.name, "options.systemMessage")));
        Some(NodeOp::Agent {
            model: model.name.clone(),
            memory: memory.map(|m| m.name.clone()),
            history,
            parser: parser.map(|p| p.name.clone()),
            text: Box::new(text),
            system,
        })
    }

    /// The (model, memory, parser) sub-nodes of an agent, with the
    /// cardinality checks. Owned clones: the checks report through the
    /// collector and the ops take names, not references.
    fn agent_sub_nodes(&mut self, node: &WorkflowNode) -> AgentSubNodes {
        let Some(subs) = self.graph.sub_nodes.get(&node.name) else {
            return Some(None);
        };
        let models: Vec<WorkflowNode> = subs
            .iter()
            .filter(|s| s.kind == SubNodeKind::Model)
            .map(|s| s.node.clone())
            .collect();
        let memories: Vec<WorkflowNode> = subs
            .iter()
            .filter(|s| s.kind == SubNodeKind::Memory)
            .map(|s| s.node.clone())
            .collect();
        let parsers: Vec<WorkflowNode> = subs
            .iter()
            .filter(|s| s.kind == SubNodeKind::OutputParser)
            .map(|s| s.node.clone())
            .collect();
        if parsers.len() > 1 {
            self.fail(
                "FC210",
                &node.name,
                format!(
                    "agent accepts at most one output parser, found {}",
                    parsers.len()
                ),
                None,
            );
            return None;
        }
        if models.len() != 1 {
            self.fail(
                "FC210",
                &node.name,
                format!(
                    "agent needs exactly one language model, found {}",
                    models.len()
                ),
                None,
            );
            return None;
        }
        if memories.len() > 1 {
            self.fail(
                "FC210",
                &node.name,
                format!("agent accepts at most one memory, found {}", memories.len()),
                None,
            );
            return None;
        }
        Some(Some((
            models[0].clone(),
            memories.first().cloned(),
            parsers.first().cloned(),
        )))
    }

    /// chainLlm@1.7: the message list plus the query, no parser or memory.
    fn chain_op(&mut self, node: &WorkflowNode, p: &Map<String, Value>) -> Option<NodeOp> {
        let subs = self
            .graph
            .sub_nodes
            .get(&node.name)
            .cloned()
            .unwrap_or_default();
        if subs.iter().any(|s| s.kind == SubNodeKind::OutputParser) {
            self.fail(
                "FC207",
                &node.name,
                "a connected output parser is not supported on chainLlm yet".to_string(),
                None,
            );
            return None;
        }
        if subs.iter().any(|s| s.kind == SubNodeKind::Memory) {
            self.fail(
                "FC210",
                &node.name,
                "a connected memory is not supported on chainLlm in the compiled subset"
                    .to_string(),
                None,
            );
            return None;
        }
        let models: Vec<&WorkflowNode> = subs
            .iter()
            .filter(|s| s.kind == SubNodeKind::Model)
            .map(|s| &s.node)
            .collect();
        if models.len() != 1 {
            self.fail(
                "FC210",
                &node.name,
                format!(
                    "chainLlm needs exactly one language model, found {}",
                    models.len()
                ),
                None,
            );
            return None;
        }
        let mut messages = Vec::new();
        let values = p
            .get("messages")
            .and_then(Value::as_object)
            .and_then(|m| m.get("messageValues"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (i, value) in values.iter().enumerate() {
            // No type = n8n's UI default: SystemMessagePromptTemplate.
            let ty = match value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("SystemMessagePromptTemplate")
            {
                "SystemMessagePromptTemplate" => "system",
                "AIMessagePromptTemplate" => "ai",
                "HumanMessagePromptTemplate" => "human",
                other => {
                    self.fail(
                        "FC210",
                        &node.name,
                        format!("message type '{other}' is not supported in the compiled subset"),
                        Some(&format!("messages.messageValues[{i}].type")),
                    );
                    return None;
                }
            };
            messages.push(ChainMessage {
                ty: ty.to_string(),
                message: Box::new(self.expr(
                    value.get("message").unwrap_or(&Value::Null),
                    &node.name,
                    &format!("messages.messageValues[{i}].message"),
                )),
            });
        }
        let text = self.expr(p.get("text").unwrap_or(&Value::Null), &node.name, "text");
        Some(NodeOp::Chain {
            model: models[0].name.clone(),
            messages,
            text: Box::new(text),
        })
    }

    /// httpRequest@4.3: the one shape the flows use.
    fn http_op(&mut self, node: &WorkflowNode, p: &Map<String, Value>) -> Option<NodeOp> {
        if p.get("options")
            .map(|o| !o.as_object().is_some_and(Map::is_empty))
            .unwrap_or(false)
        {
            self.fail(
                "FC210",
                &node.name,
                "httpRequest options are not supported in the compiled subset".to_string(),
                Some("options"),
            );
            return None;
        }
        let mut auth = None;
        match p.get("authentication").and_then(Value::as_str) {
            Some("predefinedCredentialType") => {
                let credential = p
                    .get("nodeCredentialType")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if credential != "openRouterApi" {
                    self.fail(
                        "FC210",
                        &node.name,
                        format!("credential type '{credential}' is not supported"),
                        Some("nodeCredentialType"),
                    );
                    return None;
                }
                auth = Some("openRouterApi".to_string());
            }
            Some("none") | None => {}
            Some(other) => {
                self.fail(
                    "FC210",
                    &node.name,
                    format!("authentication '{other}' is not supported"),
                    Some("authentication"),
                );
                return None;
            }
        }
        let mut body = Vec::new();
        if p.get("sendBody").and_then(Value::as_bool) == Some(true) {
            if p.get("contentType")
                .and_then(Value::as_str)
                .unwrap_or("json")
                != "json"
                || p.get("specifyBody")
                    .and_then(Value::as_str)
                    .unwrap_or("keypair")
                    != "keypair"
            {
                self.fail(
                    "FC210",
                    &node.name,
                    "only a JSON body from key-value pairs is supported".to_string(),
                    Some("sendBody"),
                );
                return None;
            }
            let parameters = p
                .get("bodyParameters")
                .and_then(Value::as_object)
                .and_then(|b| b.get("parameters"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for (i, parameter) in parameters.iter().enumerate() {
                body.push((
                    self.expr(
                        parameter.get("name").unwrap_or(&Value::Null),
                        &node.name,
                        &format!("bodyParameters.parameters[{i}].name"),
                    ),
                    self.expr(
                        parameter.get("value").unwrap_or(&Value::Null),
                        &node.name,
                        &format!("bodyParameters.parameters[{i}].value"),
                    ),
                ));
            }
        }
        Some(NodeOp::Http {
            method: p
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .to_string(),
            url: Box::new(self.expr(p.get("url").unwrap_or(&Value::Null), &node.name, "url")),
            auth,
            body,
        })
    }

    /// The chat-history idiom's memoryManager ops: load folds the history +
    /// last exchange; delete mirrors n8n's `{ success: true }`; insert is
    /// replaced by the history array.
    fn memory_manager_op(&mut self, node: &WorkflowNode) -> Option<NodeOp> {
        let Some(idiom) = self.idiom else {
            self.fail(
                "FC210",
                &node.name,
                "memoryManager is only supported inside the chat-history idiom".to_string(),
                None,
            );
            return None;
        };
        if node.name == idiom.load {
            return Some(NodeOp::HistoryLoad {
                agent: idiom.agent.clone(),
            });
        }
        if node.name == idiom.delete {
            return Some(NodeOp::HistoryDelete);
        }
        self.fail(
            "FC210",
            &node.name,
            "the insert memoryManager is replaced by the chat-history idiom".to_string(),
            None,
        );
        None
    }

    /// The If filter of one if@2.3 node.
    fn if_filter(&mut self, node: &WorkflowNode) -> Option<Filter> {
        let p = self.params_of(&node.name);
        let conditions = p
            .get("conditions")
            .and_then(Value::as_object)
            .and_then(|c| c.get("conditions"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut translated = Vec::new();
        for (i, condition) in conditions.iter().enumerate() {
            let ty = condition
                .get("operator")
                .and_then(Value::as_object)
                .and_then(|op| op.get("type"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !matches!(ty, "string" | "number" | "boolean" | "array" | "object") {
                self.fail(
                    "FC210",
                    &node.name,
                    format!("filter type '{ty}' is not supported by the compiled subset"),
                    None,
                );
                return None;
            }
            let operation = condition
                .get("operator")
                .and_then(Value::as_object)
                .and_then(|op| op.get("operation"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let left = self.expr(
                condition.get("leftValue").unwrap_or(&Value::Null),
                &node.name,
                &format!("conditions.conditions[{i}].leftValue"),
            );
            let right = condition.get("rightValue").map(|right| {
                Box::new(self.expr(
                    right,
                    &node.name,
                    &format!("conditions.conditions[{i}].rightValue"),
                ))
            });
            translated.push(Condition {
                r#type: ty.to_string(),
                left: Box::new(left),
                right,
                operation,
            });
        }
        Some(Filter {
            combinator: p
                .get("conditions")
                .and_then(Value::as_object)
                .and_then(|c| c.get("combinator"))
                .and_then(Value::as_str)
                .unwrap_or("and")
                .to_string(),
            case_sensitive: !p
                .get("options")
                .and_then(Value::as_object)
                .and_then(|o| o.get("ignoreCase"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            loose_type_validation: p
                .get("looseTypeValidation")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            conditions: translated,
        })
    }

    /// Lowers the whole flow: the sub-node specs, the entry chain and the
    /// joins.
    pub fn lower_flow(
        mut self,
        ids: &mut IdentifierAllocator,
        inputs_node: &WorkflowNode,
        input_defaults: Value,
        meta: crate::ir::FlowMeta,
        slug: &str,
        source_sha256: String,
    ) -> Option<FlowIr> {
        self.lower_sub_nodes();
        if self.failed {
            return None;
        }

        // The join identifiers are allocated first, like the TS codegen.
        for name in &self.structure.joins {
            crate::emit::identifiers::unique_join_name(ids, name);
        }

        let entry = self.lower_chain(inputs_node.name.as_str(), ValueRef::Inputs, ids);
        if self.failed {
            return None;
        }

        let mut joins = Vec::new();
        for name in self.structure.joins.clone() {
            let block = self.lower_chain(&name, ValueRef::Node { node: name.clone() }, ids);
            if self.failed {
                return None;
            }
            joins.push(JoinIr {
                name: name.clone(),
                block,
            });
        }

        // The prompt files the flow loads at runtime: the Inputs defaults'
        // `prompts` key plus every literal mdprompt filePath.
        let mut prompt_files: BTreeSet<String> = BTreeSet::new();
        if let Some(Value::String(prompts)) = input_defaults.get("prompts") {
            prompt_files.insert(prompts.clone());
        }
        for node in self.graph.live.values() {
            if node.r#type == "n8n-nodes-base.mdprompt"
                && let Some(Value::String(file)) = node.parameters.get("filePath")
                && !file.starts_with('=')
            {
                prompt_files.insert(file.clone());
            }
        }

        if self.failed {
            return None;
        }
        Some(FlowIr {
            node_ids: self
                .graph
                .live
                .values()
                .filter_map(|node| node.id.as_ref().map(|id| (node.name.clone(), id.clone())))
                .collect(),
            slug: slug.to_string(),
            meta,
            input_defaults,
            sub_nodes: self.sub_specs,
            joins,
            entry,
            prompt_files,
            source_sha256,
        })
    }

    /// Lowers one chain from `start`, where the first node consumes
    /// `input`.
    fn lower_chain(
        &mut self,
        start: &str,
        input: ValueRef,
        ids: &mut IdentifierAllocator,
    ) -> Block {
        let mut stmts = Vec::new();
        let mut current = start.to_string();
        let mut input = input;
        loop {
            let Some(node) = self.graph.live.get(&current).cloned() else {
                break;
            };
            // The idiom agent: the history and the representative outputs
            // come in the agent's own op (HistorySpec), so the chain needs
            // nothing extra here.
            if node.r#type == "n8n-nodes-base.if" {
                let Some(cond) = self.if_filter(&node) else {
                    break;
                };
                let (Some(on_true), Some(on_false)) = (
                    self.structure.target(&current, 0).map(str::to_string),
                    self.structure.target(&current, 1).map(str::to_string),
                ) else {
                    break;
                };
                let then = self.lower_branch(
                    &on_true,
                    ValueRef::Node {
                        node: current.clone(),
                    },
                    ids,
                );
                let els = self.lower_branch(
                    &on_false,
                    ValueRef::Node {
                        node: current.clone(),
                    },
                    ids,
                );
                stmts.push(Stmt::If {
                    name: current,
                    cond,
                    then,
                    els,
                });
                return Block { stmts };
            }
            let Some(op) = self.node_op(&node) else { break };
            stmts.push(Stmt::Node {
                name: current.clone(),
                op: Box::new(op),
                input: input.clone(),
            });
            let Some(next) = self.structure.target(&current, 0).map(str::to_string) else {
                stmts.push(Stmt::Return {
                    value: ValueRef::Node {
                        node: current.clone(),
                    },
                });
                return Block { stmts };
            };
            if self.structure.joins.contains(&next) {
                stmts.push(Stmt::CallJoin {
                    join: next,
                    value: ValueRef::Node {
                        node: current.clone(),
                    },
                });
                return Block { stmts };
            }
            input = ValueRef::Node {
                node: current.clone(),
            };
            current = next;
        }
        Block { stmts }
    }

    /// A branch target: either a join hand-off or its own chain.
    fn lower_branch(
        &mut self,
        target: &str,
        input: ValueRef,
        ids: &mut IdentifierAllocator,
    ) -> Block {
        if self.structure.joins.contains(target) {
            return Block {
                stmts: vec![Stmt::CallJoin {
                    join: target.to_string(),
                    value: input,
                }],
            };
        }
        self.lower_chain(target, input, ids)
    }
}

/// A literal jsonOutput: a JSON object, or None.
fn parse_literal_object(value: &Value) -> Option<Value> {
    let Value::String(text) = value else {
        return None;
    };
    match serde_json::from_str::<Value>(text) {
        Ok(value @ Value::Object(_)) => Some(value),
        _ => None,
    }
}

/// The `={{ … }}` wrapper of an idiom expression: strip the prefix and the
/// outer braces.
fn strip_expression(expression: &str) -> String {
    let trimmed = expression.trim();
    let Some(rest) = trimmed.strip_prefix("={{") else {
        return String::new();
    };
    let Some(inner) = rest.strip_suffix("}}") else {
        return String::new();
    };
    inner.trim().to_string()
}

// -- The parser schema (outputParserStructured@1.3) --------------------------

/// The JSON Schema of one outputParserStructured node, mirroring the TS
/// compiler's pipeline: `manual` parses `inputSchema` as-is; `fromJson`
/// infers a draft-04 schema from the example and — at typeVersion ≥ 1.3 —
/// makes every property required. The runtime validates against this data
/// (and the tool definition carries it) instead of evaluating zod code.
pub fn parser_spec(params: &Map<String, Value>, type_version: f64) -> Result<ParserSpec, String> {
    let schema_type = params
        .get("schemaType")
        .and_then(Value::as_str)
        .unwrap_or("fromJson");
    let schema = match schema_type {
        "manual" => {
            let Some(input) = params.get("inputSchema").and_then(Value::as_str) else {
                return Err("schemaType 'manual' needs inputSchema".to_string());
            };
            serde_json::from_str::<Value>(input)
                .map_err(|e| format!("inputSchema is not valid JSON: {e}"))?
        }
        "fromJson" => {
            let Some(example) = params.get("jsonSchemaExample").and_then(Value::as_str) else {
                return Err("schemaType 'fromJson' needs jsonSchemaExample".to_string());
            };
            let parsed: Value = serde_json::from_str(example)
                .map_err(|e| format!("jsonSchemaExample is not valid JSON: {e}"))?;
            let mut schema = infer_schema(&parsed);
            if type_version >= 1.3 {
                make_all_properties_required(&mut schema);
            }
            schema
        }
        other => return Err(format!("schemaType '{other}' is not supported")),
    };
    if !schema.is_object() {
        return Err("the schema must be a JSON object".to_string());
    }
    Ok(ParserSpec {
        schema,
        wraps_output: true,
        required_all: type_version >= 1.3 && schema_type == "fromJson",
    })
}

/// generate-schema's draft-04 inference: types from the JSON kinds, objects
/// recurse per key, arrays take the first element's schema.
fn infer_schema(value: &Value) -> Value {
    match value {
        Value::Null => serde_json::json!({ "type": "null" }),
        Value::Bool(_) => serde_json::json!({ "type": "boolean" }),
        Value::Number(_) => serde_json::json!({ "type": "number" }),
        Value::String(_) => serde_json::json!({ "type": "string" }),
        Value::Array(items) => serde_json::json!({
            "type": "array",
            "items": items.first().map(infer_schema).unwrap_or(serde_json::json!({})),
        }),
        Value::Object(map) => {
            let properties: serde_json::Map<String, Value> = map
                .iter()
                .map(|(key, value)| (key.clone(), infer_schema(value)))
                .collect();
            serde_json::json!({ "type": "object", "properties": properties })
        }
    }
}

/// n8n's `makeAllPropertiesRequired` (schemaParsing.js): every property of
/// an object becomes required, recursively; an array's items schema too.
fn make_all_properties_required(schema: &mut Value) {
    let Value::Object(map) = schema else { return };
    let is_property_schema =
        |value: &Value| value.as_object().is_some_and(|m| m.contains_key("type"));
    if map.get("type").and_then(Value::as_str) == Some("object")
        && let Some(properties) = map.get("properties").cloned()
        && let Value::Object(properties_map) = properties
    {
        let keys: Vec<String> = properties_map.keys().cloned().collect();
        if !keys.is_empty() {
            map.insert(
                "required".to_string(),
                Value::Array(keys.iter().map(|k| Value::String(k.clone())).collect()),
            );
        }
        let mut updated = properties_map;
        for key in keys {
            if let Some(property) = updated.get_mut(&key)
                && is_property_schema(property)
            {
                make_all_properties_required(property);
            }
        }
        map.insert("properties".to_string(), Value::Object(updated));
    }
    if map.get("type").and_then(Value::as_str) == Some("array")
        && let Some(items) = map.get("items").cloned()
        && is_property_schema(&items)
    {
        let mut items = items;
        make_all_properties_required(&mut items);
        map.insert("items".to_string(), items);
    }
}
