//! Identifier allocation for the emitted Rust: node names become unique
//! snake_case locals, collisions get `_2`, `_3`, …, and Rust keywords get a
//! trailing `_`. Joins are `join_<snake>`.

use std::collections::{BTreeSet, HashMap};

use crate::frontend::registry::js_number_string;

/// Names the runtime already declares, which the generated locals must not
/// shadow.
const RESERVED: &[&str] = &[
    "run",
    "env",
    "r",
    "expr",
    "js",
    "inputs",
    "flow_node_error",
    "value",
];

/// Rust keywords the emitted names must not collide with.
const RUST_KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn",
    "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
    "where", "while", "async", "await", "box", "priv", "try", "yield", "gen", "abstract", "become",
    "do", "final", "macro", "override", "typeof", "unsized", "virtual",
];

/// `snake_case` of an n8n node name: non-alphanumeric runs fold to `_`.
/// A name that folds empty becomes `node`; a leading digit gets `n_`.
pub fn snake_case(name: &str) -> String {
    let mut out = String::new();
    let mut previous_was_separator = false;

    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_digit() && out.is_empty() {
                out.push('n');
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            previous_was_separator = false;
        } else if !previous_was_separator && !out.is_empty() {
            out.push('_');
            previous_was_separator = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "node".to_string()
    } else {
        out
    }
}

/// Validate portable module names before touching workflow files.
pub fn module_name(slug: &str) -> std::io::Result<String> {
    let module = snake_case(slug);
    let device = matches!(module.as_str(), "con" | "prn" | "aux" | "nul")
        || (module.len() == 4
            && (module.starts_with("com") || module.starts_with("lpt"))
            && module.as_bytes()[3].is_ascii_digit());
    if !slug
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || !slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || device
        || matches!(
            module.as_str(),
            "mod" | "prompts" | "run_json" | "validate_inputs"
        )
    {
        return Err(std::io::Error::other(format!(
            "Invalid or reserved workflow slug {slug}"
        )));
    }
    Ok(module)
}

pub fn rust_name(key: &str) -> String {
    let name = snake_case(key);
    if RUST_KEYWORDS.contains(&name.as_str()) || name == "input_defaults" {
        format!("{name}_")
    } else {
        name
    }
}

pub fn raw_name(slug: &str) -> String {
    format!("{}_raw", snake_case(slug))
}

pub fn pascal(slug: &str) -> String {
    let mut out = String::new();
    for part in rust_name(slug).split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// Allocates unique snake_case identifiers; collisions get `_2`, `_3`, …
#[derive(Debug, Default)]
pub struct IdentifierAllocator {
    taken: BTreeSet<String>,
    by_key: HashMap<String, String>,
}

impl IdentifierAllocator {
    pub fn new() -> Self {
        let taken = RESERVED.iter().map(|s| s.to_string()).collect();
        Self {
            taken,
            by_key: HashMap::new(),
        }
    }

    /// Allocates (or returns) the identifier for `key`.
    pub fn allocate(&mut self, key: &str, base: &str) -> String {
        if let Some(existing) = self.by_key.get(key) {
            return existing.clone();
        }
        let mut candidate = sanitize(base);
        let mut n = 2;
        while self.taken.contains(&candidate) {
            candidate = format!("{}_{}", sanitize(base), n);
            n += 1;
        }
        self.taken.insert(candidate.clone());
        self.by_key.insert(key.to_string(), candidate.clone());
        candidate
    }

    /// The identifier allocated for `key`, or panics — a missing allocation
    /// is a programming error in the lowering.
    pub fn get(&self, key: &str) -> String {
        self.by_key
            .get(key)
            .unwrap_or_else(|| panic!("no identifier allocated for '{key}'"))
            .clone()
    }
}

/// A trailing `_` for Rust keywords and reserved runtime names.
fn sanitize(base: &str) -> String {
    if RUST_KEYWORDS.contains(&base) || RESERVED.contains(&base) {
        format!("{base}_")
    } else {
        base.to_string()
    }
}

/// The join identifier of a node name.
pub fn join_name(node: &str) -> String {
    format!("join_{}", snake_case(node))
}

/// The unique join identifier, avoiding collisions with already-allocated
/// node identifiers.
pub fn unique_join_name(ids: &mut IdentifierAllocator, node: &str) -> String {
    ids.allocate(&format!("join:{node}"), &join_name(node))
}

/// The `type@version` key uses JS number formatting; expose it for the
/// lowering's error messages.
pub fn registry_key_of(type_: &str, type_version: f64) -> String {
    format!("{type_}@{}", js_number_string(type_version))
}
