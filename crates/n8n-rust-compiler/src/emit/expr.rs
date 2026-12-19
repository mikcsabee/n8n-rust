//! The expression emitter: `Expr`/`JsExpr` IR → Rust code text. Every
//! emitted expression has type `n8n_rust_runtime::js::JsVal`; the values the
//! nodes take convert with `into_json()` / `to_js_string()` at the
//! consumption site, exactly where the TS runtime's implicit coercions sat.
//!
//! Expression reads that can fail (`r.item`, `JSON.parse`) attribute with
//! `.at(flow, node)` so the failure carries the node that evaluated it,
//! like n8n failing the node the expression belongs to.

use crate::ir::{Expr, JsExpr};

/// Rust string literal for an arbitrary string.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// The emitter context every expression carries: the flow slug and the
/// node whose parameters are being evaluated.
pub struct ExprCtx<'i> {
    pub flow: &'i str,
    pub node: &'i str,
}

/// Emits one parameter value: an expression of type `JsVal`.
pub fn emit_expr(expr: &Expr, ctx: &ExprCtx<'_>) -> String {
    match expr {
        Expr::Lit { value } => lit(value),
        Expr::Js { expr } => emit_js(expr, ctx),
        Expr::Tmpl { parts } => {
            let items = parts
                .iter()
                .map(|part| match part {
                    crate::ir::TmplPart::Text { text } => {
                        format!(
                            "n8n_rust_runtime::js::JsVal::json(serde_json::json!({}))",
                            esc(text)
                        )
                    }
                    crate::ir::TmplPart::Expr { expr } => emit_expr(expr, ctx),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "n8n_rust_runtime::js::JsVal::json(serde_json::json!(n8n_rust_runtime::js::tmpl(&[{items}])))"
            )
        }
        // A failed translation never reaches emission — the flow already
        // failed with FC306 — but the slot keeps the output total.
        Expr::Failed => "n8n_rust_runtime::js::JsVal::undefined()".to_string(),
    }
}

/// JSON escape sequences and numeric literals are not necessarily valid Rust tokens.
pub fn json_literal(value: &serde_json::Value) -> String {
    format!(
        "serde_json::from_str::<serde_json::Value>({:?}).expect(\"compiler JSON\")",
        value.to_string()
    )
}

/// A JSON literal as `JsVal`.
fn lit(value: &serde_json::Value) -> String {
    format!("n8n_rust_runtime::js::JsVal::json({})", json_literal(value))
}

/// The string an expression yields where a Rust `String` is needed.
pub fn emit_string(expr: &Expr, ctx: &ExprCtx<'_>) -> String {
    format!("{}.to_js_string()", emit_expr(expr, ctx))
}

/// The JSON value an expression yields where a `Value` is needed.
pub fn emit_json(expr: &Expr, ctx: &ExprCtx<'_>) -> String {
    format!("{}.into_json()", emit_expr(expr, ctx))
}

/// The JSON value a filter operand yields: `undefined` stays distinct from
/// `null` (the marker object), because n8n compares them differently —
/// `undefined < 0.65` is false, `null < 0.65` is true.
pub fn emit_filter_json(expr: &Expr, ctx: &ExprCtx<'_>) -> String {
    format!("{}.into_json_strict()", emit_expr(expr, ctx))
}

/// Emits one translated JS expression: `JsVal`-typed Rust code.
pub fn emit_js(expr: &JsExpr, ctx: &ExprCtx<'_>) -> String {
    let at = format!(".at({}, {})", esc(ctx.flow), esc(ctx.node));
    match expr {
        JsExpr::Literal { value } => lit(value),
        JsExpr::Const { name } => match name.as_str() {
            "undefined" => "n8n_rust_runtime::js::JsVal::undefined()".to_string(),
            "NaN" => "n8n_rust_runtime::js::JsVal::number(f64::NAN)".to_string(),
            "Infinity" => "n8n_rust_runtime::js::JsVal::number(f64::INFINITY)".to_string(),
            other => format!(
                "n8n_rust_runtime::js::JsVal::json(serde_json::json!({}))",
                esc(other)
            ),
        },
        JsExpr::NodeItem { node, path } | JsExpr::NodeAccessor { node, path, .. } => {
            // `.first()`/`.last()` on a single-item node is the item itself.
            format!("r.item({}){}?.path(&[{}])", esc(node), at, path_keys(path))
        }
        JsExpr::NodeExecuted { node } => format!(
            "n8n_rust_runtime::js::JsVal::json(serde_json::json!(r.executed({})))",
            esc(node)
        ),
        JsExpr::InputItem { path } => {
            if path.is_empty() {
                "input_item.clone()".to_string()
            } else {
                format!("input_item.path(&[{}])", path_keys(path))
            }
        }
        JsExpr::GlobalCall { name, args } => {
            // One runtime entry point: it carries the caught-throw
            // semantics (a throwing argument skips the call, like n8n's
            // `expr()` catch).
            let emitted: Vec<String> = args.iter().map(|arg| emit_js(arg, ctx)).collect();
            format!(
                "n8n_rust_runtime::js::global_call({}, &[{}])",
                esc(name),
                emitted.join(", ")
            )
        }
        JsExpr::JsonCall { op, arg } => match op.as_str() {
            "stringify" => format!("n8n_rust_runtime::js::stringify(&{})", emit_js(arg, ctx)),
            "parse" => format!(
                "n8n_rust_runtime::js::parse(&{}).map_err(n8n_rust_runtime::MessageError){at}?",
                emit_js(arg, ctx)
            ),
            other => format!("n8n_rust_runtime::js::JsVal::undefined() /* json.{other} */"),
        },
        JsExpr::MathCall { op, args } => format!(
            "n8n_rust_runtime::js::math({}, &[{}])",
            esc(op),
            args.iter()
                .map(|arg| emit_js(arg, ctx))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        JsExpr::ObjectCall { op, arg } => format!(
            "n8n_rust_runtime::js::object_{}(&{})",
            match op.as_str() {
                "keys" => "keys",
                _ => "values",
            },
            emit_js(arg, ctx)
        ),
        JsExpr::Length { value } => {
            format!("n8n_rust_runtime::js::length(&{})", emit_js(value, ctx))
        }
        JsExpr::Binary { op, left, right } => match op.as_str() {
            "+" => format!(
                "n8n_rust_runtime::js::add(&{}, &{})",
                emit_js(left, ctx),
                emit_js(right, ctx)
            ),
            other => format!(
                "n8n_rust_runtime::js::arithmetic({}, &{}, &{})",
                esc(other),
                emit_js(left, ctx),
                emit_js(right, ctx)
            ),
        },
        JsExpr::Compare { op, left, right } => format!(
            "n8n_rust_runtime::js::compare({}, &{}, &{})",
            esc(op),
            emit_js(left, ctx),
            emit_js(right, ctx)
        ),
        JsExpr::Not { value } => format!("n8n_rust_runtime::js::not(&{})", emit_js(value, ctx)),
        JsExpr::Logical { op, left, right } => match op.as_str() {
            // Short-circuit, like JS: `a && b` is b when a is truthy else a.
            "&&" => format!(
                "if n8n_rust_runtime::js::JsVal::truthy(&{left}) {{ {right} }} else {{ {left} }}",
                left = emit_js(left, ctx),
                right = emit_js(right, ctx),
            ),
            "||" => format!(
                "if n8n_rust_runtime::js::JsVal::truthy(&{left}) {{ {left} }} else {{ {right} }}",
                left = emit_js(left, ctx),
                right = emit_js(right, ctx),
            ),
            "??" => format!(
                "n8n_rust_runtime::js::nullish_or(&{}, &{})",
                emit_js(left, ctx),
                emit_js(right, ctx)
            ),
            other => format!("/* {other} */ n8n_rust_runtime::js::JsVal::undefined()"),
        },
        JsExpr::Cond { cond, then, els } => format!(
            "if n8n_rust_runtime::js::JsVal::truthy(&{}) {{ {} }} else {{ {} }}",
            emit_js(cond, ctx),
            emit_js(then, ctx),
            emit_js(els, ctx),
        ),
        JsExpr::TryOr { body, fallback } => format!(
            "(|| -> Result<n8n_rust_runtime::js::JsVal, n8n_rust_runtime::FlowError> {{ Ok({}) }})().unwrap_or({})",
            emit_js(body, ctx),
            emit_js(fallback, ctx),
        ),
        JsExpr::ObjectLit { fields } => {
            let inserts = fields
                .iter()
                .map(|(key, value)| match key {
                    JsExpr::Literal { value: key_value } => format!(
                        "out.insert(serde_json::json!({key_value}).to_string(), {}.into_json());",
                        emit_js(value, ctx)
                    ),
                    other => format!(
                        "out.insert({}.into_json().to_string(), {}.into_json());",
                        emit_js(other, ctx),
                        emit_js(value, ctx)
                    ),
                })
                .collect::<Vec<_>>();
            format!(
                "{{ let mut out = serde_json::Map::new(); {} n8n_rust_runtime::js::JsVal::json(serde_json::Value::Object(out)) }}",
                inserts.join(" ")
            )
        }
        JsExpr::ArrayLit { items } => format!(
            "n8n_rust_runtime::js::JsVal::json(serde_json::Value::Array(vec![{}]))",
            items
                .iter()
                .map(|item| format!("{}.into_json()", emit_js(item, ctx)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The `&["a", "b"]` path array.
fn path_keys(path: &[String]) -> String {
    path.iter()
        .map(|key| esc(key))
        .collect::<Vec<_>>()
        .join(", ")
}
