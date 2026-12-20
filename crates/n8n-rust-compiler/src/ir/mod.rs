//! The typed IR between lowering and emission: `FlowIr` (one per flow),
//! built from the pruned live graph, with expressions translated to
//! `JsExpr` — the subset of JS the Rust runtime evaluates. The IR is
//! serializable; its JSON snapshots are the reviewed artifact while the
//! emitter doesn't exist yet.

pub mod lower;
pub mod structure;

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::Value;

use crate::frontend::prune::SubNodeKind;

/// The n8n workflow's id and name, kept for the generated index.
#[derive(Debug, Clone, Serialize)]
pub struct FlowMeta {
    pub id: Option<String>,
    pub name: Option<String>,
}

/// One chain of the compiled flow: statements run in order, each producing
/// an item that feeds the next.
#[derive(Debug, Clone, Serialize)]
pub struct Block {
    pub stmts: Vec<Stmt>,
}

/// The compiled flow, ready to print.
#[derive(Debug, Clone, Serialize)]
pub struct FlowIr {
    pub node_ids: std::collections::BTreeMap<String, String>,
    pub slug: String,
    pub meta: FlowMeta,
    /// The Inputs node's literal defaults (the merged item's base).
    pub input_defaults: Value,
    /// Sub-node specs keyed by their node name (models, memories, parsers).
    pub sub_nodes: Vec<SubNodeIr>,
    /// The join functions, in emission order.
    pub joins: Vec<JoinIr>,
    /// The chain starting at the Inputs node.
    pub entry: Block,
    /// The prompt files the flow loads at runtime (from the Inputs defaults'
    /// `prompts` key plus every literal mdprompt filePath).
    pub prompt_files: BTreeSet<String>,
    /// The source document's sha256, pinned by the generated index.
    pub source_sha256: String,
}

/// One sub-node attached to an agent or chainLlm.
#[derive(Debug, Clone, Serialize)]
pub struct SubNodeIr {
    /// The n8n node name (the identifier key).
    pub name: String,
    pub kind: SubNodeKind,
    pub spec: SubSpec,
}

/// The compiled form of a sub-node's parameters.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SubSpec {
    /// lmChatOpenRouter@1.
    ChatModel {
        model: Box<Expr>,
        options: Vec<(String, Expr)>,
    },
    /// memoryBufferWindow@1.3.
    WindowMemory {
        session_key: Box<Expr>,
        /// The `contextWindowLength`; n8n's default is 5.
        k: u32,
    },
    /// outputParserStructured@1.3, as the JSON Schema the runtime validates
    /// against (data, not code).
    Parser { schema: ParserSpec },
}

/// A filter of an If node: combinator, case sensitivity, loose typing, and
/// the conditions.
#[derive(Debug, Clone, Serialize)]
pub struct Filter {
    pub combinator: String,
    pub case_sensitive: bool,
    pub loose_type_validation: bool,
    pub conditions: Vec<Condition>,
}

/// One If condition: `left <operation> right`.
#[derive(Debug, Clone, Serialize)]
pub struct Condition {
    /// "string" | "number" | "boolean" | "array" | "object".
    pub r#type: String,
    pub left: Box<Expr>,
    pub right: Option<Box<Expr>>,
    pub operation: String,
}

/// One emitted statement.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Stmt {
    /// A node producing an item: `let x = node(input)`.
    Node {
        name: String,
        op: Box<NodeOp>,
        input: ValueRef,
    },
    /// An If split with both branches.
    If {
        name: String,
        cond: Filter,
        then: Block,
        els: Block,
    },
    /// The chain ends by returning an item.
    Return { value: ValueRef },
    /// The chain ends by delegating to a join.
    CallJoin { join: String, value: ValueRef },
}

/// How a statement references the item it consumes.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ValueRef {
    /// The entry: the Inputs node has no predecessor item (the compiled
    /// runtime merges the defaults under the caller's inputs).
    Inputs,
    /// A previously declared node's item, by its n8n node name.
    Node { node: String },
}

/// The compiled operation of one n8n node.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NodeOp {
    /// set@3.4 with manual assignments.
    SetFields { fields: Vec<SetField> },
    /// set@3.4 raw mode, with the include folding the TS compiler emits.
    SetRaw { value: Box<Expr> },
    /// merge@3.2: a single-input merge passes its item through.
    Passthrough,
    /// crypto@1 generating a uuid into a field.
    Uuid { field: String },
    /// mdprompt@1 load: loads and parses a prompt file.
    LoadPrompts { file: Box<Expr> },
    /// mdprompt@1 compile.
    MdCompile { template: Box<Expr>, vars: Vec<Var> },
    /// callback@1: invoke the `callback` on the Values item, pass through.
    Callback,
    /// openRouterDecision@1.
    Decision {
        model: Box<Expr>,
        state: Box<Expr>,
        questions: Box<Expr>,
        options: Vec<(String, Expr)>,
    },
    /// agent@3.
    Agent {
        model: String,
        /// The window-memory sub-node feeding the agent, when wired.
        memory: Option<String>,
        /// The chat-history idiom's history, when the agent is its target.
        history: Option<HistorySpec>,
        /// The outputParserStructured sub-node, when wired.
        parser: Option<String>,
        text: Box<Expr>,
        system: Option<Box<Expr>>,
    },
    /// chainLlm@1.7.
    Chain {
        model: String,
        messages: Vec<ChainMessage>,
        text: Box<Expr>,
    },
    /// booleanParse@1.
    BooleanParse { value: Box<Expr> },
    /// httpRequest@4.3.
    Http {
        method: String,
        url: Box<Expr>,
        auth: Option<String>,
        body: Vec<(Expr, Expr)>,
    },
    /// The chat-history idiom's load manager: folds the history + last
    /// exchange into the grouped `messages`.
    HistoryLoad { agent: String },
    /// The chat-history idiom's delete manager: mirrors n8n's
    /// `{ success: true }` output.
    HistoryDelete,
    /// The idiom's insert manager never emits — the history array replaces
    /// it — but the IR keeps the node named so reads resolve.
    HistoryInsert,
}

/// One set@3.4 manual assignment.
#[derive(Debug, Clone, Serialize)]
pub struct SetField {
    pub name: String,
    /// "string" | "number" | "boolean" | "object" | "array".
    pub ty: String,
    pub value: Box<Expr>,
}

/// One mdprompt compile variable.
#[derive(Debug, Clone, Serialize)]
pub struct Var {
    pub key: String,
    pub value: Box<Expr>,
}

/// One chainLlm message.
#[derive(Debug, Clone, Serialize)]
pub struct ChainMessage {
    /// "system" | "ai" | "human".
    pub ty: String,
    pub message: Box<Expr>,
}

/// The chat-history idiom's history, computed before the agent runs.
#[derive(Debug, Clone, Serialize)]
pub struct HistorySpec {
    /// The If's leftValue expression, where the history comes from.
    pub source: Box<Expr>,
    /// The memory's contextWindowLength.
    pub k: u32,
    /// The nodes the idiom removed, whose representative outputs the
    /// runtime records so `$('Removed')` reads stay resolvable.
    pub removed: Vec<String>,
}

/// A join function: a named continuation that merges branch items.
#[derive(Debug, Clone, Serialize)]
pub struct JoinIr {
    pub name: String,
    pub block: Block,
}

/// The expression IR: literals, templates and translated JS.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Expr {
    /// A JSON literal (string, number, bool, object, array, null).
    Lit { value: Value },
    /// A template: literal text parts and interpolated expressions, joined
    /// with `""` — n8n's mixed `={{ ... }}` values.
    Tmpl { parts: Vec<TmplPart> },
    /// A translated expression in the supported subset.
    Js { expr: JsExpr },
    /// `undefined`: an expression that failed to translate. Lowering
    /// reports the diagnostic; the IR keeps the slot so emission could
    /// still proceed (it never does — errors fail the flow).
    Failed,
}

/// One part of a template.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TmplPart {
    Text { text: String },
    Expr { expr: Expr },
}

/// The JS expression subset the Rust runtime evaluates. The variants cover
/// exactly what the compiled flows use (the B5 translation table); anything
/// else is FC306 at translation time.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JsExpr {
    /// `$('X').item.json.a.b` — a node item read. A missing path yields
    /// `undefined`; an unexecuted node is a runtime error (n8n throws).
    NodeItem { node: String, path: Vec<String> },
    /// `$json.a` / `$json['a b']` — a read on the node's input item.
    InputItem { path: Vec<String> },
    /// `$('X').first().json['Key']` — a node read through an accessor.
    NodeAccessor {
        node: String,
        accessor: String,
        path: Vec<String>,
    },
    /// `$('X').isExecuted` — whether the node already ran.
    NodeExecuted { node: String },
    /// A literal value inside an expression.
    Literal { value: Value },
    /// `undefined`, `NaN`, `Infinity`.
    Const { name: String },
    /// `Number(x)`, `String(x)`, `Boolean(x)`, `parseInt(x)`, …
    GlobalCall { name: String, args: Vec<JsExpr> },
    /// `JSON.stringify(x)` / `JSON.parse(x)`.
    JsonCall { op: String, arg: Box<JsExpr> },
    /// `Math.round(x)` etc.
    MathCall { op: String, args: Vec<JsExpr> },
    /// `Object.keys(x)` / `Object.values(x)`.
    ObjectCall { op: String, arg: Box<JsExpr> },
    /// `e.length` — the JS length of a value (string chars, array items,
    /// object keys).
    Length { value: Box<JsExpr> },
    /// `a + b` (concat when either side is a string), `-`, `*`, `/`, `%`.
    Binary {
        op: String,
        left: Box<JsExpr>,
        right: Box<JsExpr>,
    },
    /// `a === b`, `!==`, `==`, `!=`, `<`, `>`, `<=`, `>=`.
    Compare {
        op: String,
        left: Box<JsExpr>,
        right: Box<JsExpr>,
    },
    /// `!x`.
    Not { value: Box<JsExpr> },
    /// `a && b` (short-circuit), `a || b`, `a ?? b`.
    Logical {
        op: String,
        left: Box<JsExpr>,
        right: Box<JsExpr>,
    },
    /// `cond ? a : b`.
    Cond {
        cond: Box<JsExpr>,
        then: Box<JsExpr>,
        els: Box<JsExpr>,
    },
    /// `(() => { try { return E } catch { return F } })()` — evaluate E,
    /// fall back to F on any error.
    TryOr {
        body: Box<JsExpr>,
        fallback: Box<JsExpr>,
    },
    /// `{ k: v, ... }` (static or computed string keys).
    ObjectLit { fields: Vec<(JsExpr, JsExpr)> },
    /// `[a, b, ...]`.
    ArrayLit { items: Vec<JsExpr> },
}

/// The JSON Schema of an outputParserStructured node — the data the runtime
/// validates against and the tool definition carries. Its shape mirrors what
/// the TS compiler emitted as zod source, minus the code: `type`, optional
/// `properties`/`required`, and the annotations the flows use.
#[derive(Debug, Clone, Serialize)]
pub struct ParserSpec {
    /// The schema document itself, in the n8n-derived shape the TS compiler
    /// produced zod from.
    pub schema: Value,
    /// n8n wraps the parser in `z.object({ output: … })`; the Rust runtime
    /// does the same around the validated schema.
    pub wraps_output: bool,
    /// The required-ness n8n's `makeAllPropertiesRequired` applied.
    pub required_all: bool,
}
