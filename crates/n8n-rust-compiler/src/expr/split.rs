use serde_json::Value;

#[derive(Debug)]
pub enum Chunk {
    Text {
        text: String,
    },
    Code {
        text: String,
        has_closing_brackets: bool,
    },
}
impl Chunk {
    pub fn is_code(&self) -> bool {
        matches!(self, Self::Code { .. })
    }
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text } | Self::Code { text, .. } => text,
        }
    }
}
pub fn expression_str(v: &Value) -> Option<&str> {
    v.as_str()?.strip_prefix('=')
}
pub fn split_parameter_value(v: &Value) -> Option<Vec<Chunk>> {
    expression_str(v).map(split_expression)
}

/// Ignore delimiters in quoted strings and balance object literals.
pub fn split_expression(mut input: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    while let Some((before, code)) = input.split_once("{{") {
        if !before.is_empty() {
            chunks.push(Chunk::Text {
                text: before.into(),
            })
        }
        let mut quote = None;
        let mut escape = false;
        let mut depth = 0;
        let mut end = None;
        for (i, ch) in code.char_indices() {
            if escape {
                escape = false;
                continue;
            }
            if let Some(q) = quote {
                if ch == '\\' {
                    escape = true
                } else if ch == q {
                    quote = None
                }
            } else {
                match ch {
                    '"' | '\'' | '`' => quote = Some(ch),
                    '{' => depth += 1,
                    '}' if depth > 0 => depth -= 1,
                    '}' if code[i..].starts_with("}}") => {
                        end = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
        }
        chunks.push(Chunk::Code {
            text: code[..end.unwrap_or(code.len())].into(),
            has_closing_brackets: end.is_some(),
        });
        input = end.map_or("", |i| &code[i + 2..]);
    }
    if !input.is_empty() {
        chunks.push(Chunk::Text { text: input.into() })
    }
    chunks
}
