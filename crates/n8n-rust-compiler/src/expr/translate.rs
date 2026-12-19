//! oxc AST → `JsExpr`: the translation of the expression subset the
//! compiled flows use. Anything outside the subset reports FC306 at the
//! node and param, with the JS construct named in the message.
//!
//! `$()`-rooted member/call chains are translated atomically at their
//! outermost node — the same shape the analyze pass consumes — so the
//! accessor and json path are read in one walk.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, Expression, ObjectPropertyKind,
    PropertyKey, Statement,
};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde_json::Value;

use crate::ir::{Expr, JsExpr, TmplPart};

/// Why an expression can't be translated, with the construct named for the
/// FC306 message.
#[derive(Debug)]
pub struct Unsupported {
    pub construct: String,
}

/// A code chunk's translation: the expression, or the reason it can't be.
pub type TranslateResult = Result<JsExpr, Unsupported>;

fn unsupported(construct: impl Into<String>) -> Unsupported {
    Unsupported {
        construct: construct.into(),
    }
}

/// Parses and translates one code chunk. FC303 (empty, does not parse,
/// trailing input) and FC305 (`this`) are translation failures here, like
/// in the TS `emitCode`.
pub fn translate_code(code: &str) -> TranslateResult {
    if code.trim().is_empty() {
        return Err(unsupported("empty expression"));
    }
    let allocator = Allocator::new();
    let expression = match Parser::new(&allocator, code, SourceType::default()).parse_expression() {
        Ok(expression) => expression,
        Err(_) => return Err(unsupported("expression does not parse")),
    };
    use oxc_span::GetSpan as _;
    if code[expression.span().end as usize..].trim() != "" {
        return Err(unsupported(
            "expression has input after its first complete expression",
        ));
    }
    if uses_this(&expression) {
        return Err(unsupported("'this' is not supported in expressions"));
    }
    translate_expression(&expression)
}

/// Translates one parameter value (with its `=` prefix) to the expression
/// IR: non-expressions round-trip as literals, a single raw code chunk
/// becomes a `Js` expression, and a mixed template becomes `Tmpl`.
pub fn translate_value(value: &Value) -> Result<Expr, Unsupported> {
    let Some(text) = value.as_str() else {
        return Ok(Expr::Lit {
            value: value.clone(),
        });
    };
    if !text.starts_with('=') {
        return Ok(Expr::Lit {
            value: Value::String(text.to_string()),
        });
    }
    let chunks = crate::expr::split::split_expression(&text[1..]);
    let mut parts: Vec<TmplPart> = Vec::new();
    for chunk in &chunks {
        match chunk {
            crate::expr::split::Chunk::Text { text } => {
                if !text.is_empty() {
                    parts.push(TmplPart::Text { text: text.clone() });
                }
            }
            crate::expr::split::Chunk::Code {
                has_closing_brackets: false,
                ..
            } => return Err(unsupported("unclosed expression")),
            crate::expr::split::Chunk::Code { text, .. } => {
                parts.push(TmplPart::Expr {
                    expr: Expr::Js {
                        expr: translate_code(text)?,
                    },
                });
            }
        }
    }
    // A code chunk with nothing around it is the raw path; a lone text
    // chunk round-trips the literal (n8n strips the `=`, so "=1" is the
    // literal string "1").
    if parts.len() == 1 {
        return Ok(match parts.remove(0) {
            TmplPart::Text { text } => Expr::Lit {
                value: Value::String(text),
            },
            TmplPart::Expr { expr } => expr,
        });
    }
    Ok(Expr::Tmpl { parts })
}

// -- The translation itself ---------------------------------------------------

/// Whether `expr` is the object/callee leg of a `$()`-rooted member/call
/// chain — the shape translated atomically at its outermost node.
fn is_dollar_rooted_leg(expr: &Expression) -> bool {
    match expr {
        Expression::CallExpression(call) => {
            node_ref_name(call).is_some() || is_dollar_rooted_leg(&call.callee)
        }
        Expression::StaticMemberExpression(member) => is_dollar_rooted_leg(&member.object),
        Expression::ComputedMemberExpression(member) => is_dollar_rooted_leg(&member.object),
        _ => false,
    }
}

/// The name of a `$('X')` call: callee is `$`, one string argument.
fn node_ref_name(call: &oxc_ast::ast::CallExpression) -> Option<String> {
    let Expression::Identifier(ident) = &call.callee else {
        return None;
    };
    if ident.name.as_str() != "$" {
        return None;
    }
    if call.arguments.len() != 1 {
        return None;
    }
    let Some(Expression::StringLiteral(literal)) = call.arguments[0].as_expression() else {
        return None;
    };
    literal.value.as_str().map(str::to_string)
}

/// One member/call step of a `$()` chain, in call-upward (source) order.
enum ChainStep {
    /// `.<name>`
    Static(String),
    /// `['key']` — `Some` for a string-literal key, `None` for dynamic.
    Computed(Option<String>),
    /// A call on the previous step.
    Call,
}

/// Translates a `$()`-rooted member/call chain at its outermost node:
/// walks down to the `$('X')` call collecting steps, then interprets them
/// in source order — `.item`/`.isExecuted`/`.first()`/`.last()` accessors,
/// the `.json` marker, then the path keys.
fn translate_dollar_chain(chain: &Expression) -> TranslateResult {
    let mut steps_down: Vec<ChainStep> = Vec::new();
    let mut name: Option<String> = None;
    let mut current = chain;
    loop {
        match current {
            Expression::CallExpression(call) => {
                if let Some(found) = node_ref_name(call) {
                    name = Some(found);
                    break;
                }
                steps_down.push(ChainStep::Call);
                current = &call.callee;
            }
            Expression::StaticMemberExpression(member) => {
                steps_down.push(ChainStep::Static(member.property.name.to_string()));
                current = &member.object;
            }
            Expression::ComputedMemberExpression(member) => {
                let key = match &member.expression {
                    Expression::StringLiteral(literal) => {
                        literal.value.as_str().map(str::to_string)
                    }
                    Expression::NumericLiteral(literal) => Some(js_index_string(literal.value)),
                    _ => None,
                };
                steps_down.push(ChainStep::Computed(key));
                current = &member.object;
            }
            _ => break,
        }
    }
    let Some(node) = name else {
        return Err(unsupported("node reference"));
    };

    // Interpret the steps in source order.
    let mut accessor: Option<String> = None;
    let mut saw_json = false;
    let mut path: Vec<String> = Vec::new();
    let mut pending_call: Option<String> = None;
    // `.length` after a json path is the JS length property of the resolved
    // value (a string's UTF-16 length, an array's items), not a path key —
    // for example, `items.length`.
    let mut terminal_length = false;
    for step in steps_down.into_iter().rev() {
        match step {
            ChainStep::Static(prop) => {
                if !saw_json && prop == "json" {
                    saw_json = true;
                } else if !saw_json && accessor.is_none() && prop == "item" {
                    accessor = Some(".item".to_string());
                } else if !saw_json && accessor.is_none() && prop == "isExecuted" {
                    return Ok(JsExpr::NodeExecuted { node });
                } else if !saw_json
                    && accessor.is_none()
                    && matches!(prop.as_str(), "first" | "last")
                {
                    pending_call = Some(prop);
                } else if saw_json && prop == "length" {
                    terminal_length = true;
                } else if saw_json {
                    path.push(prop);
                } else {
                    return Err(unsupported(format!(
                        "member read '.{prop}' on a node reference"
                    )));
                }
            }
            ChainStep::Computed(key) => {
                if saw_json && let Some(key) = key {
                    path.push(key);
                } else {
                    return Err(unsupported("dynamic key on a node reference"));
                }
            }
            ChainStep::Call => {
                if let Some(prop) = pending_call.take() {
                    accessor = Some(format!(".{prop}()"));
                } else {
                    return Err(unsupported("method call on a node reference"));
                }
            }
        }
    }
    let read = match accessor.as_deref() {
        // `$('X').item.json.a` and the n8n-legacy `$('X').json.a` both read
        // the executed node's item.
        Some(".item") | None if saw_json => JsExpr::NodeItem { node, path },
        Some(".item") | None => JsExpr::NodeItem { node, path },
        Some(accessor) if saw_json => JsExpr::NodeAccessor {
            node,
            accessor: accessor.to_string(),
            path,
        },
        Some(_) => return Err(unsupported("node reference without a json path")),
    };
    if terminal_length {
        return Ok(JsExpr::Length {
            value: Box::new(read),
        });
    }
    Ok(read)
}

/// Translates one oxc expression node.
pub fn translate_expression(expr: &Expression) -> TranslateResult {
    match expr {
        // Literals.
        Expression::BooleanLiteral(literal) => Ok(JsExpr::Literal {
            value: Value::Bool(literal.value),
        }),
        Expression::NullLiteral(_) => Ok(JsExpr::Literal { value: Value::Null }),
        Expression::NumericLiteral(literal) => Ok(JsExpr::Literal {
            value: number_value(literal.value),
        }),
        Expression::StringLiteral(literal) => Ok(JsExpr::Literal {
            value: Value::String(js_str_to_string(&literal.value)),
        }),
        Expression::TemplateLiteral(template) => {
            // A template with no interpolations is its cooked string.
            if template.expressions.is_empty() {
                let text = template
                    .quasis
                    .iter()
                    .map(|quasi| cooked_str(quasi))
                    .collect::<String>();
                return Ok(JsExpr::Literal {
                    value: Value::String(text),
                });
            }
            Err(unsupported("template literal with interpolations"))
        }

        // `$json` reads and named constants.
        Expression::Identifier(ident) if ident.name.as_str() == "$json" => {
            Ok(JsExpr::InputItem { path: Vec::new() })
        }
        Expression::Identifier(ident)
            if matches!(ident.name.as_str(), "undefined" | "NaN" | "Infinity") =>
        {
            Ok(JsExpr::Const {
                name: ident.name.to_string(),
            })
        }
        Expression::Identifier(ident) => Err(unsupported(format!("identifier '{}'", ident.name))),

        // `$('X')…` chains, consumed atomically at the outermost node.
        Expression::StaticMemberExpression(member) if is_dollar_rooted_leg(&member.object) => {
            translate_dollar_chain(expr)
        }
        Expression::ComputedMemberExpression(member) if is_dollar_rooted_leg(&member.object) => {
            translate_dollar_chain(expr)
        }
        Expression::CallExpression(call) if is_dollar_rooted_leg(&call.callee) => {
            // The try/catch IIFE check first: `(() => { try … })()` is not a
            // $() chain, but a call whose callee is an arrow.
            if let Some((body, fallback)) = try_catch_parts(call) {
                return Ok(JsExpr::TryOr {
                    body: Box::new(translate_expression(body)?),
                    fallback: Box::new(translate_expression(fallback)?),
                });
            }
            translate_dollar_chain(expr)
        }

        // Calls.
        Expression::CallExpression(call) => translate_call(call),

        // Member reads on translated values.
        Expression::StaticMemberExpression(member) => {
            let object = translate_expression(&member.object)?;
            static_member_read(object, &member.property.name)
        }
        Expression::ComputedMemberExpression(member) => {
            let object = translate_expression(&member.object)?;
            let key = match &member.expression {
                Expression::StringLiteral(literal) => literal.value.as_str().map(str::to_string),
                Expression::NumericLiteral(literal) => Some(js_index_string(literal.value)),
                Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
                    Some(template.quasis.iter().map(cooked_str).collect::<String>())
                }
                _ => None,
            };
            let Some(key) = key else {
                return Err(unsupported("computed member with a dynamic key"));
            };
            computed_member_read(object, &key)
        }
        Expression::ChainExpression(chain) => {
            use oxc_ast::ast::ChainElement;
            match &chain.expression {
                ChainElement::CallExpression(call) => translate_call(call),
                ChainElement::StaticMemberExpression(member) => {
                    let object = translate_expression(&member.object)?;
                    static_member_read(object, &member.property.name)
                }
                ChainElement::ComputedMemberExpression(member) => {
                    let object = translate_expression(&member.object)?;
                    computed_member_read(object, &computed_key(&member.expression)?)
                }
                _ => Err(unsupported("chain expression")),
            }
        }

        // Operators.
        Expression::BinaryExpression(binary) => {
            let op = binary.operator.as_str().to_string();
            let left = Box::new(translate_expression(&binary.left)?);
            let right = Box::new(translate_expression(&binary.right)?);
            if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%") {
                Ok(JsExpr::Binary { op, left, right })
            } else if matches!(
                op.as_str(),
                "==" | "!=" | "===" | "!==" | "<" | ">" | "<=" | ">="
            ) {
                Ok(JsExpr::Compare { op, left, right })
            } else {
                Err(unsupported(format!("binary operator '{op}'")))
            }
        }
        Expression::LogicalExpression(logical) => {
            use oxc_ast::ast::LogicalOperator;
            let op = match logical.operator {
                LogicalOperator::And => "&&",
                LogicalOperator::Or => "||",
                LogicalOperator::Coalesce => "??",
            };
            Ok(JsExpr::Logical {
                op: op.to_string(),
                left: Box::new(translate_expression(&logical.left)?),
                right: Box::new(translate_expression(&logical.right)?),
            })
        }
        Expression::UnaryExpression(unary) => {
            if unary.operator.is_not() {
                return Ok(JsExpr::Not {
                    value: Box::new(translate_expression(&unary.argument)?),
                });
            }
            if unary.operator == oxc_ast::ast::UnaryOperator::UnaryNegation
                && let Expression::NumericLiteral(literal) = &unary.argument
            {
                return Ok(JsExpr::Literal {
                    value: number_value(-literal.value),
                });
            }
            Err(unsupported(format!(
                "unary operator '{}'",
                unary.operator.as_str()
            )))
        }
        Expression::ConditionalExpression(conditional) => Ok(JsExpr::Cond {
            cond: Box::new(translate_expression(&conditional.test)?),
            then: Box::new(translate_expression(&conditional.consequent)?),
            els: Box::new(translate_expression(&conditional.alternate)?),
        }),

        // Object and array literals.
        Expression::ObjectExpression(object) => {
            let mut fields = Vec::new();
            for property in &object.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else {
                    return Err(unsupported("spread in an object literal"));
                };
                let key = match &property.key {
                    PropertyKey::StaticIdentifier(name) => JsExpr::Literal {
                        value: Value::String(name.name.to_string()),
                    },
                    PropertyKey::StaticStringLiteral(literal) => JsExpr::Literal {
                        value: Value::String(js_str_to_string(&literal.value)),
                    },
                    PropertyKey::StaticNumericLiteral(literal) => JsExpr::Literal {
                        value: Value::String(js_index_string(literal.value)),
                    },
                    PropertyKey::StringLiteral(literal) => JsExpr::Literal {
                        value: Value::String(js_str_to_string(&literal.value)),
                    },
                    PropertyKey::NumericLiteral(literal) => JsExpr::Literal {
                        value: Value::String(js_index_string(literal.value)),
                    },
                    // A computed key with a string-valued expression.
                    PropertyKey::TemplateLiteral(template) if template.expressions.is_empty() => {
                        JsExpr::Literal {
                            value: Value::String(template.quasis.iter().map(cooked_str).collect()),
                        }
                    }
                    key => {
                        if let Some(key_expr) = key.as_expression() {
                            // A computed key: translate it as the key value.
                            translate_expression(key_expr)?
                        } else {
                            return Err(unsupported("computed object key"));
                        }
                    }
                };
                fields.push((key, translate_expression(&property.value)?));
            }
            Ok(JsExpr::ObjectLit { fields })
        }
        Expression::ArrayExpression(array) => {
            let mut items = Vec::new();
            for element in &array.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(_) => {
                        return Err(unsupported("spread in an array literal"));
                    }
                    other => match other.as_expression() {
                        Some(item) => items.push(translate_expression(item)?),
                        None => return Err(unsupported("array hole")),
                    },
                }
            }
            Ok(JsExpr::ArrayLit { items })
        }

        // Parenthesized: transparent.
        Expression::ParenthesizedExpression(paren) => translate_expression(&paren.expression),

        // The remaining shapes are outside the subset by construction.
        other => Err(unsupported(construct_of(other))),
    }
}

/// A member read `object.key` (static access): a path step on an item read,
/// or the `length` method on another value.
fn static_member_read(object: JsExpr, property: &str) -> TranslateResult {
    if property == "length" {
        return Ok(JsExpr::Length {
            value: Box::new(object),
        });
    }
    match object {
        JsExpr::NodeItem { node, path } => Ok(JsExpr::NodeItem {
            node,
            path: push(path, property),
        }),
        JsExpr::InputItem { path } => Ok(JsExpr::InputItem {
            path: push(path, property),
        }),
        JsExpr::NodeAccessor {
            node,
            accessor,
            path,
        } => Ok(JsExpr::NodeAccessor {
            node,
            accessor,
            path: push(path, property),
        }),
        _ => Err(unsupported(format!("member read '.{property}'"))),
    }
}

/// A computed member read `object['key']`: always a path step — even
/// `['length']`, which is a key, not the method.
fn computed_member_read(object: JsExpr, key: &str) -> TranslateResult {
    match object {
        JsExpr::NodeItem { node, path } => Ok(JsExpr::NodeItem {
            node,
            path: push(path, key),
        }),
        JsExpr::InputItem { path } => Ok(JsExpr::InputItem {
            path: push(path, key),
        }),
        JsExpr::NodeAccessor {
            node,
            accessor,
            path,
        } => Ok(JsExpr::NodeAccessor {
            node,
            accessor,
            path: push(path, key),
        }),
        _ => Err(unsupported("computed member read on this value")),
    }
}

fn push(mut path: Vec<String>, key: &str) -> Vec<String> {
    path.push(key.to_string());
    path
}

/// The call translation: the try/catch IIFE, the allow-listed globals
/// (`Number`, `JSON.stringify`, `Math.round`, `Object.keys`), and the
/// `$()` chains (already consumed above).
fn translate_call(call: &oxc_ast::ast::CallExpression) -> TranslateResult {
    if let Some((body, fallback)) = try_catch_parts(call) {
        return Ok(JsExpr::TryOr {
            body: Box::new(translate_expression(body)?),
            fallback: Box::new(translate_expression(fallback)?),
        });
    }
    fn args<'c>(call: &'c oxc_ast::ast::CallExpression<'c>) -> Option<Vec<&'c Expression<'c>>> {
        call.arguments
            .iter()
            .map(Argument::as_expression)
            .collect::<Option<Vec<_>>>()
    }
    // `Number(x)` / `String(x)` / `Boolean(x)` / `parseInt(x)` / …
    if let Expression::Identifier(ident) = &call.callee {
        let name = ident.name.as_str();
        if matches!(
            name,
            "Number" | "String" | "Boolean" | "parseInt" | "parseFloat" | "isNaN" | "isFinite"
        ) {
            let Some(arguments) = args(call) else {
                return Err(unsupported(format!("spread argument in {name}(…)")));
            };
            if arguments.len() != 1 {
                return Err(unsupported(format!(
                    "'{name}' with {} arguments",
                    arguments.len()
                )));
            }
            return Ok(JsExpr::GlobalCall {
                name: name.to_string(),
                args: vec![translate_expression(arguments[0])?],
            });
        }
        return Err(unsupported(format!("call of '{name}'")));
    }
    // `JSON.stringify(x)` / `JSON.parse(x)` / `Math.round(x)` /
    // `Object.keys(x)`; any other member call names its method.
    if let Expression::StaticMemberExpression(member) = &call.callee {
        if let Expression::Identifier(ident) = &member.object {
            let (namespace, op) = (ident.name.as_str(), member.property.name.as_str());
            let translated_args =
                |call: &oxc_ast::ast::CallExpression<'_>| -> Result<Vec<JsExpr>, Unsupported> {
                    let Some(arguments) = args(call) else {
                        return Err(unsupported("spread argument"));
                    };
                    let mut out = Vec::new();
                    for argument in arguments {
                        out.push(translate_expression(argument)?);
                    }
                    Ok(out)
                };
            return match (namespace, op) {
                ("JSON", "stringify") | ("JSON", "parse") => {
                    let mut translated = translated_args(call)?;
                    if translated.len() != 1 {
                        return Err(unsupported(format!(
                            "JSON.{op} with {} arguments",
                            translated.len()
                        )));
                    }
                    let arg = Box::new(translated.remove(0));
                    Ok(JsExpr::JsonCall {
                        op: op.to_string(),
                        arg,
                    })
                }
                ("Math", "round" | "floor" | "ceil" | "min" | "max" | "abs") => {
                    Ok(JsExpr::MathCall {
                        op: op.to_string(),
                        args: translated_args(call)?,
                    })
                }
                ("Object", "keys" | "values") => {
                    let mut translated = translated_args(call)?;
                    if translated.len() != 1 {
                        return Err(unsupported(format!(
                            "Object.{op} with {} arguments",
                            translated.len()
                        )));
                    }
                    let arg = Box::new(translated.remove(0));
                    Ok(JsExpr::ObjectCall {
                        op: op.to_string(),
                        arg,
                    })
                }
                _ => Err(unsupported(format!("call of '{namespace}.{op}'"))),
            };
        }
        // A member call on any other receiver (`$json.x.toBoolean()`,
        // `$json.list.push(1)`): name the method.
        let property = member.property.name.as_str();
        return Err(unsupported(format!("call of '{property}'")));
    }
    Err(unsupported("call expression"))
}

/// Whether the try/catch IIFE idiom: an arrow with no params, whose body is
/// one `try { return E } catch { return F }`, called immediately with no
/// arguments. Returns the (body, fallback) pair.
fn try_catch_parts<'a>(
    call: &'a oxc_ast::ast::CallExpression<'a>,
) -> Option<(&'a Expression<'a>, &'a Expression<'a>)> {
    if !call.arguments.is_empty() {
        return None;
    }
    // The idiom is written parenthesized: `(() => { … })()`.
    let callee = match &call.callee {
        Expression::ParenthesizedExpression(paren) => &paren.expression,
        other => other,
    };
    let Expression::ArrowFunctionExpression(arrow) = callee else {
        return None;
    };
    if !arrow.params.items.is_empty() || arrow.params.rest.is_some() {
        return None;
    }
    let ArrowFunctionBody::FunctionBody(body) = &arrow.body else {
        return None;
    };
    if body.statements.len() != 1 {
        return None;
    }
    let Statement::TryStatement(try_stmt) = &body.statements[0] else {
        return None;
    };
    let Some(handler) = &try_stmt.handler else {
        return None;
    };
    if try_stmt.block.body.len() != 1 || handler.body.body.len() != 1 {
        return None;
    }
    // The catch binding may be absent or a plain identifier (`catch (e)`).
    let handler_param_ok = handler.param.is_none()
        || matches!(
            handler.param.as_ref().map(|p| &p.pattern),
            Some(oxc_ast::ast::BindingPattern::BindingIdentifier(_))
        );
    if !handler_param_ok {
        return None;
    }
    let (Statement::ReturnStatement(try_return), Statement::ReturnStatement(catch_return)) =
        (&try_stmt.block.body[0], &handler.body.body[0])
    else {
        return None;
    };
    Some((
        try_return.argument.as_ref()?,
        catch_return.argument.as_ref()?,
    ))
}

/// Whether the tree contains a `this` expression (FC305).
fn uses_this(expr: &Expression) -> bool {
    // A shallow dedicated walk: `this` can appear anywhere, but the subset
    // has no functions other than the IIFE, so a full recursive check of
    // every node is still cheap and simple via serialization-free matching.
    fn walk(expr: &Expression) -> bool {
        match expr {
            Expression::ThisExpression(_) => true,
            Expression::CallExpression(call) => {
                if let Some((body, fallback)) = try_catch_parts(call) {
                    return walk(body) || walk(fallback);
                }
                walk(&call.callee)
                    || call
                        .arguments
                        .iter()
                        .any(|a| a.as_expression().is_some_and(walk))
            }
            Expression::StaticMemberExpression(member) => walk(&member.object),
            Expression::ComputedMemberExpression(member) => {
                walk(&member.object) || walk(&member.expression)
            }
            Expression::BinaryExpression(binary) => walk(&binary.left) || walk(&binary.right),
            Expression::LogicalExpression(logical) => walk(&logical.left) || walk(&logical.right),
            Expression::UnaryExpression(unary) => walk(&unary.argument),
            Expression::ConditionalExpression(conditional) => {
                walk(&conditional.test)
                    || walk(&conditional.consequent)
                    || walk(&conditional.alternate)
            }
            Expression::ArrayExpression(array) => array
                .elements
                .iter()
                .any(|e| e.as_expression().is_some_and(walk)),
            Expression::ObjectExpression(object) => object.properties.iter().any(|p| match p {
                ObjectPropertyKind::ObjectProperty(property) => walk(&property.value),
                ObjectPropertyKind::SpreadProperty(spread) => walk(&spread.argument),
            }),
            Expression::ParenthesizedExpression(paren) => walk(&paren.expression),
            Expression::TemplateLiteral(template) => template.expressions.iter().any(walk),
            _ => false,
        }
    }
    walk(expr)
}

/// The static key of a computed member expression: a string literal, a
/// template with no interpolations, or an integral index.
fn computed_key(expr: &Expression) -> Result<String, Unsupported> {
    match expr {
        Expression::StringLiteral(literal) => Ok(js_str_to_string(&literal.value)),
        Expression::NumericLiteral(literal) => Ok(js_index_string(literal.value)),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            Ok(template.quasis.iter().map(cooked_str).collect())
        }
        _ => Err(unsupported("computed member with a dynamic key")),
    }
}

/// JSStr as an owned String: `None` cooked (invalid escapes) yields empty,
/// matching what the subset's templates can produce.
fn js_str_to_string(value: &oxc_str::JSStr<'_>) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// The cooked text of a template element (JSStr's Option wraps possible
/// invalid escapes; the subset's templates are plain).
fn cooked_str(quasi: &oxc_ast::ast::TemplateElement<'_>) -> String {
    quasi
        .value
        .cooked
        .as_ref()
        .and_then(|c| c.as_str())
        .unwrap_or_default()
        .to_string()
}

fn number_value(value: f64) -> Value {
    // Integral doubles serialize as integers (JS prints 100, not 100.0),
    // keeping the IR stable and the emitted literals clean.
    if value.fract() == 0.0 && value.is_finite() && value.abs() < i64::MAX as f64 {
        Value::Number(serde_json::Number::from(value as i64))
    } else {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

/// JS `String(number)` for an array index: integral doubles print without
/// the decimal point.
fn js_index_string(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() && value.abs() < 1e21 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// The construct name for an FC306 message.
fn construct_of(expr: &Expression) -> String {
    match expr {
        Expression::AssignmentExpression(_) => "assignment",
        Expression::NewExpression(_) => "new expression",
        Expression::RegExpLiteral(_) => "regex literal",
        Expression::TaggedTemplateExpression(_) => "tagged template literal",
        Expression::ArrowFunctionExpression(_) => "arrow function",
        Expression::FunctionExpression(_) => "function expression",
        Expression::AwaitExpression(_) => "await expression",
        Expression::YieldExpression(_) => "yield expression",
        Expression::UpdateExpression(_) => "update expression",
        Expression::ThisExpression(_) => "this",
        Expression::SequenceExpression(_) => "sequence expression",
        _ => "expression",
    }
    .to_string()
}
