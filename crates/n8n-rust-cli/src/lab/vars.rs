//! The `vars`/`globals` block evaluator. The blocks are JS `const` declarations — object/array/
//! string/number/boolean/null literals, template literals without tags, unary
//! minus, references to earlier consts, spreads of earlier consts. Any call,
//! `new`, assignment to a non-declared name, or non-literal construct is
//! rejected with the TS messages, so a lab file cannot reach out of its
//! sandbox.

use std::collections::BTreeMap;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpressionElement, BindingPattern, Expression, ObjectPropertyKind, PropertyKey, Statement,
};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde_json::Value;

use crate::error::CliError;

/// The TS `compileVars`'s error prefix.
const INVALID_JS_PREFIX: &str = "Invalid JavaScript code:\n";

/// Evaluates the `const` declarations of one block (or several joined by
/// newlines) into `name → value`, in declaration order.
pub fn compile_vars(code: &str) -> Result<BTreeMap<String, Value>, CliError> {
    if code.trim().is_empty() {
        return Ok(BTreeMap::new());
    }

    let allocator = Allocator::new();
    let parsed = Parser::new(&allocator, code, SourceType::default()).parse();
    if parsed.diagnostics.has_errors() {
        // The parser's diagnostics carry the same wording acorn's did
        // (line and column), which the TS error stringified.
        let message = parsed
            .diagnostics
            .iter()
            .map(|error| error.message.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(CliError::message(format!(
            "{INVALID_JS_PREFIX}{message}\n\nCode:\n{code}"
        )));
    }

    let mut scope: BTreeMap<String, Value> = BTreeMap::new();
    for statement in parsed.program.body {
        let declaration = match statement {
            Statement::VariableDeclaration(declaration) => declaration,
            // A bare expression statement parses and contributes nothing
            // (the TS sandbox ran it and ignored the result).
            Statement::ExpressionStatement(_) => continue,
            other => {
                return Err(CliError::message(format!(
                    "{INVALID_JS_PREFIX}{} is not allowed\n\nCode:\n{code}",
                    statement_kind(&other)
                )));
            }
        };
        for declarator in &declaration.declarations {
            let name = match &declarator.id {
                // Destructuring patterns would need the sandbox's full
                // assignment semantics; the lab files never use them.
                BindingPattern::BindingIdentifier(identifier) => {
                    identifier.name.as_str().to_string()
                }
                _ => {
                    return Err(CliError::message(format!(
                        "{INVALID_JS_PREFIX}destructuring declarations are not allowed\n\nCode:\n{code}"
                    )));
                }
            };
            let Some(init) = &declarator.init else {
                return Err(CliError::message(format!(
                    "{INVALID_JS_PREFIX}const '{name}' has no value\n\nCode:\n{code}"
                )));
            };
            let value = eval_expression(init, &scope, code)?;
            scope.insert(name, value);
        }
    }
    Ok(scope)
}

/// Evaluates the merged `globals` + `vars` of a test into one map, the
/// `getCompiledTestVariables` behaviour: globals first, the test's vars
/// merged over them (later declarations win).
pub fn compiled_test_variables(
    vars: &str,
    globals: Option<&str>,
) -> Result<BTreeMap<String, Value>, CliError> {
    let mut merged = BTreeMap::new();
    if let Some(globals) = globals {
        merged.extend(compile_vars(globals)?);
    }
    merged.extend(compile_vars(vars)?);
    Ok(merged)
}

/// What a non-declaration statement is called in the rejection message.
fn statement_kind(statement: &Statement<'_>) -> &'static str {
    match statement {
        Statement::FunctionDeclaration(_) => "function declaration",
        Statement::ClassDeclaration(_) => "class declaration",
        Statement::IfStatement(_) => "if statement",
        Statement::ForStatement(_)
        | Statement::ForInStatement(_)
        | Statement::ForOfStatement(_) => "for loop",
        Statement::WhileStatement(_) | Statement::DoWhileStatement(_) => "while loop",
        Statement::ReturnStatement(_) => "return statement",
        Statement::ThrowStatement(_) => "throw statement",
        Statement::TryStatement(_) => "try statement",
        Statement::SwitchStatement(_) => "switch statement",
        Statement::BlockStatement(_) => "block statement",
        _ => "statement",
    }
}

/// One expression's value. Everything outside the literal subset is an
/// error naming the construct — the same policy as the compiler's FC306,
/// applied to the lab files instead of the flow expressions.
fn eval_expression(
    expression: &Expression<'_>,
    scope: &BTreeMap<String, Value>,
    code: &str,
) -> Result<Value, CliError> {
    let unsupported = |construct: &str| -> Result<Value, CliError> {
        Err(CliError::message(format!(
            "{INVALID_JS_PREFIX}{construct} is not allowed\n\nCode:\n{code}"
        )))
    };
    match expression {
        Expression::StringLiteral(literal) => Ok(Value::String(
            literal.value.as_str().unwrap_or_default().to_string(),
        )),
        Expression::NumericLiteral(literal) => Ok(number_value(literal.value)),
        Expression::BooleanLiteral(literal) => Ok(Value::Bool(literal.value)),
        Expression::NullLiteral(_) => Ok(Value::Null),
        Expression::Identifier(identifier) => {
            let name = identifier.name.as_str();
            match scope.get(name) {
                Some(value) => Ok(value.clone()),
                None => Err(CliError::message(format!(
                    "{INVALID_JS_PREFIX}identifier '{name}' is not declared\n\nCode:\n{code}"
                ))),
            }
        }
        Expression::TemplateLiteral(template) => {
            // The subset's templates alternate cooked pieces and
            // expressions, starting and ending with a cooked piece.
            let mut out = String::new();
            for (index, quasi) in template.quasis.iter().enumerate() {
                if let Some(cooked) = quasi.value.cooked.as_ref() {
                    out.push_str(cooked.as_str().unwrap_or_default());
                }
                if let Some(inner) = template.expressions.get(index) {
                    let value = eval_expression(inner, scope, code)?;
                    out.push_str(&json_to_js_string(&value));
                }
            }
            Ok(Value::String(out))
        }
        Expression::ObjectExpression(object) => {
            let mut map = serde_json::Map::new();
            for property in &object.properties {
                match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        let key = match &property.key {
                            PropertyKey::StaticIdentifier(identifier) => {
                                identifier.name.as_str().to_string()
                            }
                            PropertyKey::StaticStringLiteral(literal) => {
                                literal.value.as_str().unwrap_or_default().to_string()
                            }
                            PropertyKey::StringLiteral(literal) => {
                                literal.value.as_str().unwrap_or_default().to_string()
                            }
                            PropertyKey::StaticNumericLiteral(literal) => {
                                format!("{}", literal.value as i64)
                            }
                            PropertyKey::NumericLiteral(literal) => {
                                format!("{}", literal.value as i64)
                            }
                            // The computed-key shapes (`{[k]: v}`) live in the
                            // INHERIT variants; anything not statically a
                            // key is one of them.
                            other => match other.as_expression() {
                                Some(expression) => {
                                    let value = eval_expression(expression, scope, code)?;
                                    json_to_js_string(&value)
                                }
                                None => return unsupported(&format!("{other:?} property key")),
                            },
                        };
                        let value = eval_expression(&property.value, scope, code)?;
                        map.insert(key, value);
                    }
                    ObjectPropertyKind::SpreadProperty(spread) => {
                        // A spread of an earlier const: merge its keys.
                        let value = eval_expression(&spread.argument, scope, code)?;
                        match value {
                            Value::Object(other) => {
                                for (key, item) in other {
                                    map.insert(key, item);
                                }
                            }
                            _ => return unsupported("a spread of a non-object"),
                        }
                    }
                }
            }
            Ok(Value::Object(map))
        }
        Expression::ArrayExpression(array) => {
            let mut items = Vec::with_capacity(array.elements.len());
            for element in &array.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        let value = eval_expression(&spread.argument, scope, code)?;
                        match value {
                            Value::Array(other) => items.extend(other),
                            _ => return unsupported("a spread of a non-array"),
                        }
                    }
                    ArrayExpressionElement::Elision(_) => items.push(Value::Null),
                    other => {
                        let Some(expression) = other.as_expression() else {
                            return unsupported("an array element");
                        };
                        let value = eval_expression(expression, scope, code)?;
                        items.push(value);
                    }
                }
            }
            Ok(Value::Array(items))
        }
        Expression::UnaryExpression(unary) => {
            // The supported unary: minus on a number. `typeof`, `!` etc. are
            // rejected — the lab files don't use them.
            let value = eval_expression(&unary.argument, scope, code)?;
            match (unary.operator.as_str(), &value) {
                ("-", Value::Number(number)) => {
                    Ok(number_value(-number.as_f64().unwrap_or_default()))
                }
                _ => unsupported("a unary operator"),
            }
        }
        Expression::BinaryExpression(binary) => {
            // `1 + 2` style constant folding: the numbers-only operators.
            let left = eval_expression(&binary.left, scope, code)?;
            let right = eval_expression(&binary.right, scope, code)?;
            let left_number = left.as_f64();
            let right_number = right.as_f64();
            let result = match binary.operator.as_str() {
                "+" => {
                    // JS `+` is concat if either side is a string.
                    if left.is_string() || right.is_string() {
                        let text =
                            format!("{}{}", json_to_js_string(&left), json_to_js_string(&right));
                        return Ok(Value::String(text));
                    }
                    left_number.zip(right_number).map(|(l, r)| l + r)
                }
                "-" => left_number.zip(right_number).map(|(l, r)| l - r),
                "*" => left_number.zip(right_number).map(|(l, r)| l * r),
                "/" => left_number.zip(right_number).map(|(l, r)| l / r),
                _ => None,
            };
            match result {
                Some(value) => Ok(number_value(value)),
                None => unsupported("a binary operator on non-numbers"),
            }
        }
        Expression::ParenthesizedExpression(paren) => {
            eval_expression(&paren.expression, scope, code)
        }
        // Everything else — calls, `new`, assignments, regex, tagged
        // templates, functions, `this`, member access — is outside the
        // sandbox.
        other => unsupported(&construct_of(other)),
    }
}

/// JS `String(value)` over a JSON value: strings verbatim, numbers without
/// a trailing `.0`, objects/arrays serialized.
fn json_to_js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => {
            let number = number.as_f64().unwrap_or_default();
            if number.fract() == 0.0 && number.is_finite() && number.abs() < i64::MAX as f64 {
                format!("{}", number as i64)
            } else {
                format!("{number}")
            }
        }
        Value::Bool(boolean) => boolean.to_string(),
        Value::Null => "null".to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// The construct name for a rejection message.
fn construct_of(expression: &Expression<'_>) -> String {
    let name = match expression {
        Expression::CallExpression(_) => "function calls",
        Expression::NewExpression(_) => "new expressions",
        Expression::AssignmentExpression(_) => "assignments",
        Expression::UpdateExpression(_) => "update expressions",
        Expression::RegExpLiteral(_) => "regex literals",
        Expression::TaggedTemplateExpression(_) => "tagged template literals",
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            "function values"
        }
        Expression::ThisExpression(_) => "this",
        Expression::ClassExpression(_) => "class expressions",
        Expression::AwaitExpression(_) => "await expressions",
        Expression::YieldExpression(_) => "yield expressions",
        Expression::ConditionalExpression(_) => "conditional expressions",
        Expression::LogicalExpression(_) => "logical expressions",
        Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_) => {
            "member access"
        }
        Expression::ChainExpression(_) => "chain expressions",
        Expression::ImportExpression(_) => "import",
        Expression::Super(_) => "super",
        _ => "this expression",
    };
    name.to_string()
}

/// JS numbers serialize without a trailing `.0`, and infinities don't
/// exist in JSON.
fn number_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.is_finite() && value.abs() < i64::MAX as f64 {
        Value::Number(serde_json::Number::from(value as i64))
    } else {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}
