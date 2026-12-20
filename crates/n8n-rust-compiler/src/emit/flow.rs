//! The flow emitter: `FlowIr` → one Rust module per flow, following the
//! generated-code shape: a `_raw` entry point returning the terminal item
//! (what conformance compares), a typed wrapper deserializing it, and the
//! per-flow `Inputs` struct with its `to_item` merge. Joins become `async
//! fn`s; the idiom's history becomes locals in front of the agent.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::emit::expr::{ExprCtx, esc};
use crate::emit::identifiers::IdentifierAllocator;
use crate::ir::{Block, Expr, FlowIr, HistorySpec, NodeOp, Stmt, SubSpec, ValueRef};

/// The per-flow input field spec the emitter needs from the consumer
/// config: the allowed no-default fields and their type overrides.
#[derive(Default)]
pub struct InputsSpec {
    /// Config `inputs[flow]`: field names with no default that the API
    /// still accepts.
    pub allowed: Vec<String>,
    /// Config `inputTypes[flow]`: field → "string" | "number" | "boolean" | "json".
    pub types: BTreeMap<String, String>,
}

/// One flow module's text.
pub struct FlowModule {
    pub text: String,
}

use n8n_rust_runtime::contract::{FieldType, InputContract, InputField};

fn rust_type(ty: FieldType) -> &'static str {
    match ty {
        FieldType::String => "String",
        FieldType::Boolean => "bool",
        FieldType::Number => "f64",
        FieldType::Json => "serde_json::Value",
    }
}

pub fn input_contract(ir: &FlowIr, spec: &InputsSpec) -> std::io::Result<InputContract> {
    let defaults = ir
        .input_defaults
        .as_object()
        .ok_or_else(|| std::io::Error::other("Expected object defaults"))?;
    let mut fields = Vec::new();
    for name in defaults.keys().chain(&spec.allowed) {
        if fields.iter().any(|f: &InputField| &f.name == name) {
            continue;
        }
        let ty = match spec.types.get(name).map(String::as_str) {
            Some("string") => FieldType::String,
            Some("number") => FieldType::Number,
            Some("boolean") => FieldType::Boolean,
            Some("json") => FieldType::Json,
            Some(other) => {
                return Err(std::io::Error::other(format!(
                    "Unknown input type {other} for {name}"
                )));
            }
            None => match defaults.get(name) {
                Some(Value::String(_)) => FieldType::String,
                Some(Value::Bool(_)) => FieldType::Boolean,
                Some(Value::Number(_)) => FieldType::Number,
                _ => FieldType::Json,
            },
        };
        fields.push(InputField {
            name: name.clone(),
            required: defaults.contains_key(name),
            ty,
        });
    }
    ensure_unique(fields.iter().map(|f| f.name.as_str()))?;
    ensure_unique(output_fields(ir).iter().map(|(key, _)| key.as_str()))?;
    ensure_unique(
        ir.sub_nodes
            .iter()
            .filter(|s| matches!(s.spec, SubSpec::Parser { .. }))
            .map(|s| s.name.as_str()),
    )?;
    Ok(InputContract {
        defaults: ir.input_defaults.clone(),
        fields,
    })
}
fn ensure_unique<'a>(keys: impl Iterator<Item = &'a str>) -> std::io::Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for key in keys {
        if !names.insert(rust_name(key)) {
            return Err(std::io::Error::other(format!(
                "Ambiguous Rust identifier for {key}"
            )));
        }
    }
    Ok(())
}

/// The terminal output fields: the union of every `Return`-referenced
/// node's SetFields, every field `Option<T>`.
fn output_fields(ir: &FlowIr) -> Vec<(String, String)> {
    fn collect(ir: &FlowIr, block: &Block, fields: &mut BTreeMap<String, String>) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Return { value } => {
                    let ValueRef::Node { node } = value else {
                        continue;
                    };
                    for op in find_ops(ir, node) {
                        let NodeOp::SetFields { fields: set_fields } = op else {
                            continue;
                        };
                        for field in set_fields {
                            let ty = match field.ty.as_str() {
                                "string" => "String",
                                "number" => "f64",
                                "boolean" => "bool",
                                _ => "serde_json::Value",
                            };
                            fields.insert(field.name.clone(), ty.to_string());
                        }
                    }
                }
                Stmt::If { then, els, .. } => {
                    collect(ir, then, fields);
                    collect(ir, els, fields);
                }
                _ => {}
            }
        }
    }
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    collect(ir, &ir.entry, &mut fields);
    for join in &ir.joins {
        collect(ir, &join.block, &mut fields);
    }
    fields.into_iter().collect()
}

/// The ops of the node `name`, searching every block.
fn find_ops<'i>(ir: &'i FlowIr, name: &str) -> Vec<&'i NodeOp> {
    fn walk<'i>(block: &'i Block, name: &str, ops: &mut Vec<&'i NodeOp>) {
        for stmt in &block.stmts {
            if let Stmt::Node { name: node, op, .. } = stmt
                && node == name
            {
                ops.push(op);
            }
            if let Stmt::If { then, els, .. } = stmt {
                walk(then, name, ops);
                walk(els, name, ops);
            }
        }
    }
    let mut ops = Vec::new();
    walk(&ir.entry, name, &mut ops);
    for join in &ir.joins {
        walk(&join.block, name, &mut ops);
    }
    ops
}

/// Whether any node in the IR is an agent with a wired memory.
fn needs_memories(ir: &FlowIr) -> bool {
    fn walk(block: &Block) -> bool {
        block.stmts.iter().any(|stmt| match stmt {
            Stmt::Node { op, .. } => {
                matches!(
                    op.as_ref(),
                    NodeOp::Agent {
                        memory: Some(_),
                        ..
                    }
                )
            }
            Stmt::If { then, els, .. } => walk(then) || walk(els),
            _ => false,
        })
    }
    walk(&ir.entry) || ir.joins.iter().any(|j| walk(&j.block))
}

/// Whether the flow carries the chat-history idiom (an agent with history).
fn has_history(ir: &FlowIr) -> bool {
    fn walk(block: &Block) -> bool {
        block.stmts.iter().any(|stmt| match stmt {
            Stmt::Node { op, .. } => {
                matches!(
                    op.as_ref(),
                    NodeOp::Agent {
                        history: Some(_),
                        ..
                    }
                )
            }
            Stmt::If { then, els, .. } => walk(then) || walk(els),
            _ => false,
        })
    }
    walk(&ir.entry) || ir.joins.iter().any(|j| walk(&j.block))
}

/// Emits one flow module.
pub fn emit_flow(ir: &FlowIr, spec: &InputContract, version: &str) -> FlowModule {
    let mut ids = IdentifierAllocator::new();
    for name in all_node_names(ir) {
        let base = crate::emit::identifiers::snake_case(&name);
        ids.allocate(&name, &base);
    }
    for join in &ir.joins {
        crate::emit::identifiers::unique_join_name(&mut ids, &join.name);
    }

    let mut out = String::new();
    out.push_str(&format!(
        "// Generated by n8n-rust-compiler {version} from {:?}.n8n.json. Do not edit.\n",
        ir.slug
    ));
    out.push_str(&format!(
        "// Workflow: {:?} ({:?})\n",
        ir.meta.id.as_deref().unwrap_or(""),
        ir.meta.name.as_deref().unwrap_or("")
    ));
    out.push_str(&format!("// sourceSha256: {}\n", ir.source_sha256));
    out.push_str("#![allow(clippy::all, unused_variables, unused_mut)] // generated straight-line code\n\nuse n8n_rust_runtime::FlowErrorAt as _;\n\n");

    // The parser schemas the flow's agents use, as functions (`json!` is
    // not const-evaluable).
    for sub in &ir.sub_nodes {
        if let SubSpec::Parser { schema } = &sub.spec {
            out.push_str(&format!(
                "/// The outputParserStructured `{:?}` node's schema, in the\n/// bindTools form: n8n's zod→JSON-Schema converter adds\n/// `additionalProperties: false` to every object and pins the draft-07\n/// `$schema` at the root.\nfn parser_schema_{}() -> serde_json::Value {{\n    {}\n}}\n\n",
                sub.name,
                rust_name(&sub.name),
                compact(&bindtools_schema(&schema.schema)),
            ));
        }
    }

    let struct_name = inputs_struct_name(&ir.slug);
    out.push_str(&emit_inputs_struct(ir, spec, &struct_name));

    let output_type = format!("{}Output", pascal(&ir.slug));
    let outputs = output_fields(ir);
    if outputs.is_empty() {
        out.push_str(&format!("pub type {output_type}=serde_json::Value;\n"))
    } else {
        out.push_str(&emit_output_struct(&output_type, &outputs))
    }

    for join in &ir.joins {
        out.push_str(&emit_join(
            ir,
            &join.name,
            &join.block,
            &ids,
            needs_memories(ir),
        ));
    }

    out.push_str(&emit_raw(ir, &ids, &struct_name));

    out.push_str(&format!(
        "\n/// The typed entry point: the raw item deserialized into the flow's output.\npub async fn {slug}(inputs: &{struct_name}, env: &n8n_rust_runtime::run::FlowEnv<'_>) -> Result<{output_type}, n8n_rust_runtime::FlowError> {{\n    let raw = {raw_name}(inputs, env).await?;\n    Ok(serde_json::from_value(raw).map_err(|error| n8n_rust_runtime::FlowError::flow_level({slug_lit}, error))?)\n}}\n",
        slug = rust_name(&ir.slug),
        raw_name = super::identifiers::raw_name(&ir.slug),
        slug_lit = esc(&ir.slug),
        struct_name = struct_name,
        output_type = output_type,
    ));

    FlowModule { text: out }
}

/// Every node name in the IR, in first-seen order (If branches included).
fn all_node_names(ir: &FlowIr) -> Vec<String> {
    fn walk(block: &Block, names: &mut Vec<String>) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Node { name, .. } | Stmt::If { name, .. }
                    if !names.iter().any(|n| n == name) =>
                {
                    names.push(name.clone());
                }
                _ => {}
            }
            let _ = &names;
            if let Stmt::If { then, els, .. } = stmt {
                walk(then, names);
                walk(els, names);
            }
        }
    }
    let mut names: Vec<String> = Vec::new();
    walk(&ir.entry, &mut names);
    for join in &ir.joins {
        walk(&join.block, &mut names);
    }
    names
}

fn inputs_struct_name(slug: &str) -> String {
    format!("{}Inputs", pascal(slug))
}

use super::identifiers::{pascal, rust_name};

fn snake_field(name: &str) -> String {
    rust_name(name)
}

/// The Inputs struct + input_defaults + to_item.
fn emit_inputs_struct(ir: &FlowIr, spec: &InputContract, struct_name: &str) -> String {
    let fields = &spec.fields;
    let mut out = String::new();
    out.push_str("/// The flow's typed inputs: the n8n keys the API accepts.\n");
    out.push_str(&format!(
        "#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]\n#[serde(deny_unknown_fields)]\npub struct {struct_name} {{\n"
    ));
    for InputField {
        name: key,
        ty,
        required,
    } in fields
    {
        let ty = rust_type(*ty);
        let rust_name = snake_field(key);
        if *required {
            out.push_str(&format!(
                "    #[serde(rename = {key_lit})]\n    pub {rust_name}: {ty},\n",
                key_lit = esc(key),
            ));
        } else {
            out.push_str(&format!(
                "    #[serde(rename = {key_lit}, default)]\n    pub {rust_name}: Option<{ty}>,\n",
                key_lit = esc(key),
            ));
        }
    }
    out.push_str("}\n\n");

    out.push_str(&format!(
        "/// The Inputs node's literal defaults, the base `to_item` merges under\n/// the caller's fields.\npub fn input_defaults() -> serde_json::Value {{\n    {defaults}\n}}\n\nimpl {struct_name} {{\n    /// The Inputs node's item: the defaults merged under the caller's fields.\n    pub fn to_item(&self) -> serde_json::Value {{\n        let mut item = input_defaults();\n        let object = item.as_object_mut().expect(\"the defaults are an object\");\n",
        defaults = compact(&ir.input_defaults),
    ));
    for InputField {
        name: key,
        required,
        ..
    } in fields
    {
        let rust_name = snake_field(key);
        if *required {
            out.push_str(&format!(
                "        object.insert({key_lit}.to_string(), serde_json::json!(self.{rust_name}));\n",
                key_lit = esc(key),
            ));
        } else {
            out.push_str(&format!(
                "        if let Some(value) = &self.{rust_name} {{\n            object.insert({key_lit}.to_string(), serde_json::json!(value));\n        }}\n",
                key_lit = esc(key),
            ));
        }
    }
    out.push_str("        item\n    }\n}\n\n");
    out
}

/// The typed output struct: every field optional.
fn emit_output_struct(name: &str, fields: &[(String, String)]) -> String {
    let mut out = String::new();
    out.push_str("/// The flow's typed output: the terminal node's item. Every field is\n/// optional — an expression yielding `undefined` records as `null`.\n");
    out.push_str(&format!(
        "#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]\npub struct {name} {{\n"
    ));
    for (key, ty) in fields {
        out.push_str(&format!(
            "    #[serde(rename = {key_lit}, default)]\n    pub {field}: Option<{ty}>,\n",
            key_lit = esc(key),
            field = snake_field(key),
        ));
    }
    out.push_str("}\n\n");
    out
}

/// One join function. The memories map is passed in so window memories
/// share across the whole run, like the TS registry on the Run.
fn emit_join(
    ir: &FlowIr,
    join_name: &str,
    block: &Block,
    ids: &IdentifierAllocator,
    memories: bool,
) -> String {
    let ident = ids.get(&format!("join:{join_name}"));
    let memories_param = if memories {
        "mut memories: &mut std::collections::HashMap<String, n8n_rust_runtime::memory::WindowMemory>, "
    } else {
        ""
    };
    format!(
        "/// The join continuation `{join_name:?}`: merges the branch items and runs on.\nasync fn {ident}(mut r: &mut n8n_rust_runtime::run::Run<'_>, {memories_param}item: serde_json::Value) -> Result<serde_json::Value, n8n_rust_runtime::FlowError> {{\n    let input_item = n8n_rust_runtime::js::JsVal::json(item);\n{body}}}\n\n",
        body = emit_block(ir, block, ids, 1),
    )
}

/// The raw entry point.
fn emit_raw(ir: &FlowIr, ids: &IdentifierAllocator, struct_name: &str) -> String {
    let mut prelude = String::new();
    if needs_memories(ir) {
        prelude.push_str(
            "    let mut memories: std::collections::HashMap<String, n8n_rust_runtime::memory::WindowMemory> = std::collections::HashMap::new();\n",
        );
    }
    if has_history(ir) {
        // The idiom agent assigns the history before reading it; the
        // initializer exists only for the declaration.
        prelude.push_str(
            "    #[allow(unused_mut, unused_assignments)]\n    let mut history: Vec<n8n_rust_runtime::llm::Msg> = Vec::new();\n",
        );
    }
    format!(
        "/// The raw entry point: the terminal item, the shape conformance compares.\npub async fn {raw_name}(inputs: &{struct_name}, env: &n8n_rust_runtime::run::FlowEnv<'_>) -> Result<serde_json::Value, n8n_rust_runtime::FlowError> {{\n    let mut r = n8n_rust_runtime::run::Run::new({slug_lit}, env);\n{prelude}{body}}}\n",
        raw_name = super::identifiers::raw_name(&ir.slug),
        slug_lit = esc(&ir.slug),
        struct_name = struct_name,
        prelude = prelude,
        body = emit_block(ir, &ir.entry, ids, 1),
    )
}

/// Emits one block's statements; every path terminates in a `return`.
fn emit_block(ir: &FlowIr, block: &Block, ids: &IdentifierAllocator, depth: usize) -> String {
    let mut out = String::new();
    let pad = "    ".repeat(depth);
    for (index, stmt) in block.stmts.iter().enumerate() {
        match stmt {
            Stmt::Node { name, op, input } => {
                let ident = ids.get(name);
                let name_lit = esc(name);
                let start = event(ir, name, "Start", false);
                let finish = event(ir, name, "Finish", false);
                out.push_str(&format!("{pad}{start}\n"));
                if index == 0 && matches!(input, ValueRef::Inputs) {
                    // The Inputs node: the caller's inputs merged under the
                    // defaults — the compiled entry, exactly the TS shape.
                    out.push_str(&format!(
                        "{pad}let {ident} = inputs.to_item();\n{pad}r.record({name_lit}, {ident}.clone());\n{pad}{finish}\n{pad}let input_item = n8n_rust_runtime::js::JsVal::json({ident}.clone());\n",
                    ));
                    continue;
                }
                out.push_str(&emit_node_op(ir, op, name, &ident, depth));
                out.push_str(&format!(
                    "{pad}r.record({name_lit}, {ident}.clone());\n{pad}{finish}\n{pad}let input_item = n8n_rust_runtime::js::JsVal::json({ident}.clone());\n",
                ));
            }
            Stmt::If {
                name,
                cond,
                then,
                els,
            } => {
                out.push_str(&emit_if(ir, name, cond, then, els, ids, depth));
                return out;
            }
            Stmt::Return { value } => {
                out.push_str(&format!(
                    "{pad}return Ok({});\n",
                    value_expr(value, ids, ir),
                ));
                return out;
            }
            Stmt::CallJoin { join, value } => {
                let event = event(ir, join, "Join", true);
                out.push_str(&format!("{pad}{event}\n"));
                let memory = if needs_memories(ir) {
                    "&mut memories, "
                } else {
                    ""
                };
                out.push_str(&format!(
                    "{pad}return Ok({}(&mut r, {memory}{}).await?);\n",
                    ids.get(&format!("join:{join}")),
                    value_expr(value, ids, ir),
                ));
                return out;
            }
        }
    }
    out
}

fn value_expr(value: &ValueRef, ids: &IdentifierAllocator, ir: &FlowIr) -> String {
    match value {
        // The If node produces no `let` — a reference to it is the branch's
        // input item (n8n: the join receives the If's input).
        ValueRef::Node { node } if is_if_node(ir, node) => {
            "input_item.clone().into_json()".to_string()
        }
        ValueRef::Node { node } => ids.get(node),
        ValueRef::Inputs => "serde_json::Value::Null".to_string(),
    }
}

/// Whether `name` is an If node anywhere in the flow (produces no item
/// local; a Node and an If can never share a name).
fn is_if_node(ir: &FlowIr, name: &str) -> bool {
    fn walk(block: &Block, name: &str) -> bool {
        block
            .stmts
            .iter()
            .any(|stmt| matches!(stmt, Stmt::If { name: n, .. } if n == name))
    }
    walk(&ir.entry, name) || ir.joins.iter().any(|j| walk(&j.block, name))
}

/// The If statement: the filter evaluated, the input recorded as the If's
/// output (later `$('If')` reads), both branches emitted.
fn emit_if(
    ir: &FlowIr,
    name: &str,
    cond: &crate::ir::Filter,
    then: &Block,
    els: &Block,
    ids: &IdentifierAllocator,
    depth: usize,
) -> String {
    let pad = "    ".repeat(depth);
    let ctx = ExprCtx {
        flow: &ir.slug,
        node: name,
    };
    let at = format!(".at({}, {})", esc(&ir.slug), esc(name));
    let mut conditions = String::new();
    for condition_spec in &cond.conditions {
        let left = crate::emit::expr::emit_filter_json(&condition_spec.left, &ctx);
        let right = condition_spec
            .right
            .as_ref()
            .map(|r| crate::emit::expr::emit_filter_json(r, &ctx))
            .unwrap_or_else(|| "serde_json::Value::Null".to_string());
        conditions.push_str(&format!(
            "{pad}    n8n_rust_runtime::nodes::filter::FilterCondition {{ ty: {}, left: {}, operation: {}.to_string(), right: Some({}), right_type: None }},\n",
            esc(&condition_spec.r#type),
            left,
            esc(&condition_spec.operation),
            right,
        ));
    }
    format!(
        "{pad}{start}\n{pad}let condition_result = match (async {{ Ok::<_,n8n_rust_runtime::FlowError>(n8n_rust_runtime::nodes::filter::if_filter(&n8n_rust_runtime::nodes::filter::FilterOptions {{ combinator: {}.to_string(), case_sensitive: {}, loose_type_validation: {} }}, &[\n{conditions}{pad}]){at}?) }}).await {{ Ok(value) => value, Err(error) => {{ {failed} return Err(error); }} }};\n{pad}{branch}\n{pad}r.record({name_lit}, input_item.clone().into_json());\n{pad}{finish}\n{pad}if condition_result {{\n{then}{pad}}} else {{\n{els}{pad}}}\n",
        esc(&cond.combinator),
        cond.case_sensitive,
        cond.loose_type_validation,
        name_lit = esc(name),
        start = event(ir, name, "Start", false),
        finish = event(ir, name, "Finish", false),
        failed = event(ir, name, "Error", false),
        branch = event(ir, name, "Branch { taken: condition_result }", false),
        then = emit_block(ir, then, ids, depth + 1),
        els = emit_block(ir, els, ids, depth + 1),
    )
}

fn event(ir: &FlowIr, name: &str, kind: &str, synthetic: bool) -> String {
    let id = ir
        .node_ids
        .get(name)
        .filter(|_| !synthetic)
        .map(|id| format!("Some({})", esc(id)))
        .unwrap_or_else(|| "None".into());
    format!(
        "r.event({}, {id}, {synthetic}, n8n_rust_runtime::run::EventKind::{kind});",
        esc(name)
    )
}

/// Emits one node's operation body (the `let ident = …;` value).
fn emit_node_op(ir: &FlowIr, op: &NodeOp, node: &str, ident: &str, depth: usize) -> String {
    let pad = "    ".repeat(depth);
    let ctx = ExprCtx {
        flow: &ir.slug,
        node,
    };
    let at = format!(".at({}, {})", esc(&ir.slug), esc(node));
    let body = match op {
        NodeOp::SetFields { fields } => {
            let assignments = fields
                .iter()
                .map(|field| {
                    format!(
                        "n8n_rust_runtime::nodes::coerce::Assignment {{ name: {}.to_string(), ty: {}, value: {} }}",
                        esc(&field.name),
                        esc(&field.ty),
                        crate::emit::expr::emit_json(&field.value, &ctx)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("n8n_rust_runtime::nodes::coerce::set_fields(&[{assignments}]){at}?")
        }
        NodeOp::SetRaw { value } => format!(
            "n8n_rust_runtime::nodes::coerce::set_raw(&{}){at}?",
            crate::emit::expr::emit_json(value, &ctx)
        ),
        NodeOp::Passthrough => "input_item.clone().into_json()".to_string(),
        NodeOp::Uuid { field } => format!(
            "n8n_rust_runtime::js::with_field(&input_item.clone().into_json(), {}, serde_json::Value::String(r.uuid()))",
            esc(field)
        ),
        NodeOp::LoadPrompts { file } => format!(
            "r.load_prompts(&{}).map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}?",
            crate::emit::expr::emit_string(file, &ctx)
        ),
        NodeOp::MdCompile { template, vars } => {
            let pairs = vars
                .iter()
                .map(|var| {
                    format!(
                        "({}, {})",
                        esc(&var.key),
                        crate::emit::expr::emit_json(&var.value, &ctx)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "serde_json::json!({{ \"compiledPrompt\": n8n_rust_runtime::prompts::compile(&{}, &[{pairs}]).map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}? }})",
                crate::emit::expr::emit_string(template, &ctx),
            )
        }
        NodeOp::Callback => format!(
            "{{ r.invoke_callback({node_lit}, &input_item.clone().into_json()); input_item.into_json() }}",
            node_lit = esc(node),
        ),
        NodeOp::Decision {
            model,
            state,
            questions,
            options,
        } => {
            let option_fields = options
                .iter()
                .map(|(key, value)| {
                    format!(
                        "decision_options.insert({}.to_string(), {});",
                        esc(key),
                        crate::emit::expr::emit_json(value, &ctx)
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!(
                "{{ let mut decision_options = serde_json::Map::<String,serde_json::Value>::new(); {option_fields} n8n_rust_runtime::nodes::decision::open_router_decision(&r, &n8n_rust_runtime::nodes::decision::DecisionParams {{ model: {}, state: {}, questions: {}, options: n8n_rust_runtime::llm::DecisionOptions {{ base_url: decision_options.get(\"baseUrl\").and_then(serde_json::Value::as_str).map(str::to_string), timeout_seconds: decision_options.get(\"timeout\").and_then(serde_json::Value::as_f64) }} }}).await.map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}? }}",
                crate::emit::expr::emit_string(model, &ctx),
                crate::emit::expr::emit_json(state, &ctx),
                crate::emit::expr::emit_json(questions, &ctx),
            )
        }
        NodeOp::Agent {
            model,
            memory,
            history,
            parser,
            text,
            system,
        } => emit_agent(
            ir,
            node,
            model,
            memory.as_deref(),
            history.as_ref(),
            parser.as_deref(),
            text,
            system.as_deref(),
            &ctx,
            depth,
        ),
        NodeOp::Chain {
            model,
            messages,
            text,
        } => {
            let model_name = emit_model_name(ir, model, &ctx);
            let msgs = messages
                .iter()
                .map(|message| {
                    format!(
                        "n8n_rust_runtime::nodes::chain::ChainMessage {{ ty: {}.to_string(), message: {} }}",
                        esc(&message.ty),
                        crate::emit::expr::emit_string(&message.message, &ctx)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{{ let llm = r.env().llm; n8n_rust_runtime::nodes::chain::chain_messages(llm, &{model_name}.to_js_string(), &[{msgs}], &{}).await.map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}? }}",
                crate::emit::expr::emit_string(text, &ctx),
            )
        }
        NodeOp::BooleanParse { .. } => format!(
            "n8n_rust_runtime::nodes::boolean_parse::boolean_parse_item(&input_item.clone().into_json()).map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}?"
        ),
        NodeOp::Http {
            method,
            url,
            auth,
            body,
        } => {
            let body_fields = body
                .iter()
                .map(|(name, value)| {
                    // The body parameter names are literals: emit them as
                    // plain Rust strings (the `.to_string()` of a JsVal
                    // would JSON-quote them).
                    let name_expr = match name {
                        crate::ir::Expr::Lit { value } => {
                            format!("{}.to_string()", esc(value.as_str().unwrap_or_default()))
                        }
                        other => format!(
                            "{}.into_json().to_string()",
                            crate::emit::expr::emit_expr(other, &ctx)
                        ),
                    };
                    format!(
                        "http_body.insert({name_expr}, {}.into_json());",
                        crate::emit::expr::emit_expr(value, &ctx),
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            let body_expr = if body.is_empty() {
                "None".to_string()
            } else {
                format!(
                    "Some({{ let mut http_body = serde_json::Map::new(); {body_fields} serde_json::Value::Object(http_body) }})"
                )
            };
            format!(
                "n8n_rust_runtime::nodes::http::http_json(&r, &n8n_rust_runtime::nodes::http::HttpJsonParams {{ method: {}.to_string(), url: {}, auth: {}, body: {body_expr} }}).await.map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}?",
                esc(method),
                crate::emit::expr::emit_string(url, &ctx),
                match auth.as_deref() {
                    Some(auth) => format!("Some({}.to_string())", esc(auth)),
                    None => "None".to_string(),
                },
            )
        }
        NodeOp::HistoryLoad { agent } => format!(
            "{{ let mut idiom_messages = history.clone(); idiom_messages.extend(r.last_exchange({agent_lit}).iter().cloned()); n8n_rust_runtime::memory::group_messages_value(&idiom_messages) }}",
            agent_lit = esc(agent),
        ),
        NodeOp::HistoryDelete => "serde_json::json!({ \"success\": true })".to_string(),
        // The idiom replaces the insert manager before lowering completes;
        // reaching here means the lowering let one through.
        NodeOp::HistoryInsert => {
            "unreachable!(\"the insert memoryManager is replaced by the chat-history idiom\")"
                .to_string()
        }
    };
    let failed = event(ir, node, "Error", false);
    format!(
        "{pad}let {ident} = match (async {{ Ok::<_,n8n_rust_runtime::FlowError>({body}) }}).await {{\n{pad}    Ok(value) => value, Err(error) => {{ {failed} return Err(error); }}\n{pad}}};\n"
    )
}

/// The agent node: history locals, memory entry, parser, the call. One
/// block expression: the history statements run inside it, the call is
/// its value. Everything reading `r` is hoisted into locals first — the
/// call takes `&mut r`.
#[allow(clippy::too_many_arguments)]
fn emit_agent(
    ir: &FlowIr,
    node: &str,
    model: &str,
    memory: Option<&str>,
    history: Option<&HistorySpec>,
    parser: Option<&str>,
    text: &Expr,
    system: Option<&Expr>,
    ctx: &ExprCtx<'_>,
    depth: usize,
) -> String {
    let pad = "    ".repeat(depth);
    let at = format!(".at({}, {})", esc(&ir.slug), esc(node));
    let mut out = String::new();
    out.push_str("{\n");

    // The idiom's history, in front of the agent.
    if let Some(spec) = history {
        out.push_str(&format!(
            "{pad}history = {{ let raw = {source}; let items: Vec<n8n_rust_runtime::memory::MemoryItem> = if raw.is_null() {{ Vec::new() }} else {{ serde_json::from_value(raw).map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}? }}; n8n_rust_runtime::memory::to_msgs(&items).map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}? }};\n",
            source = crate::emit::expr::emit_json(&spec.source, ctx),
        ));
        for removed in &spec.removed {
            out.push_str(&format!(
                "{pad}r.record({removed_lit}, serde_json::json!({{}}));\n",
                removed_lit = esc(removed),
            ));
        }
    }

    if let Some(memory_name) = memory {
        let Some(sub) = ir.sub_nodes.iter().find(|s| s.name == memory_name) else {
            return format!("{pad}unreachable!(\"missing memory sub-node\")\n");
        };
        let SubSpec::WindowMemory { session_key, k } = &sub.spec else {
            return format!("{pad}unreachable!(\"not a window memory\")\n");
        };
        out.push_str(&format!(
            "{pad}let memory_key = {key};\n{pad}let memory_k = {k};\n",
            key = crate::emit::expr::emit_string(session_key, ctx),
            k = k,
        ));
    }
    out.push_str(&format!(
        "{pad}let agent_text = {text};\n",
        text = crate::emit::expr::emit_string(text, ctx),
    ));
    if let Some(system) = system {
        out.push_str(&format!(
            "{pad}let agent_system = {system};\n",
            system = crate::emit::expr::emit_string(system, ctx),
        ));
    }

    let memory_expr = match memory {
        Some(_) => "Some(memories.entry(memory_key).or_insert_with(|| n8n_rust_runtime::memory::WindowMemory::new(memory_k)))".to_string(),
        None => "None".to_string(),
    };
    let history_expr = match history {
        Some(spec) => format!(
            "if history.len() > {window} {{ history[history.len() - {window}..].to_vec() }} else {{ history.clone() }}",
            window = 2 * spec.k as usize,
        ),
        None => "Vec::new()".to_string(),
    };
    let parser_expr = match parser {
        Some(parser_name) => format!(
            "Some(&n8n_rust_runtime::nodes::parser::structured_parser(parser_schema_{}()))",
            rust_name(parser_name),
        ),
        None => "None".to_string(),
    };
    let system_expr = match system {
        Some(_) => "Some(agent_system)".to_string(),
        None => "None".to_string(),
    };

    out.push_str(&format!(
        "{pad}let llm = r.env().llm; let model_name = {model_expr}.to_js_string(); n8n_rust_runtime::nodes::agent_run::agent_run(&mut r, {node_lit}, n8n_rust_runtime::nodes::agent_run::AgentParams {{ llm, model: &model_name, memory: {memory_expr}, history: {history_expr}, text: agent_text, system: {system_expr}, output_parser: {parser_expr} }}).await.map_err(|error| n8n_rust_runtime::MessageError(error.to_string())){at}?\n{pad}}}\n",
        model_expr = emit_model_name(ir, model, ctx),
        node_lit = esc(node),
    ));
    out
}

/// The agent/chain model name: the ChatModel sub-node's model expression,
/// evaluated over the node's input.
fn emit_model_name(ir: &FlowIr, model: &str, ctx: &ExprCtx<'_>) -> String {
    let Some(sub) = ir.sub_nodes.iter().find(|s| s.name == model) else {
        return "n8n_rust_runtime::js::JsVal::json(serde_json::json!(\"\"))".to_string();
    };
    let SubSpec::ChatModel { model, .. } = &sub.spec else {
        return "n8n_rust_runtime::js::JsVal::json(serde_json::json!(\"\"))".to_string();
    };
    crate::emit::expr::emit_expr(model, ctx)
}

/// Compact JSON for embedding in `json!`.
fn compact(value: &Value) -> String {
    super::expr::json_literal(value)
}

/// The bindTools form of a parser schema's inner nodes: LangChain's
/// zod→JSON-Schema converter (`toJsonSchema`) adds `additionalProperties:
/// false` to every object-typed node. The draft-07 `$schema` pin sits at
/// the `z.object({ output })` wrapper's root, which the runtime's
/// `structured_parser` builds.
fn bindtools_schema(schema: &Value) -> Value {
    fn walk(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut out = serde_json::Map::new();
                for (key, item) in map {
                    out.insert(key.clone(), walk(item));
                }
                if out.get("type").and_then(Value::as_str) == Some("object")
                    && !out.contains_key("additionalProperties")
                {
                    out.insert("additionalProperties".to_string(), Value::Bool(false));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(walk).collect()),
            other => other.clone(),
        }
    }
    walk(schema)
}
