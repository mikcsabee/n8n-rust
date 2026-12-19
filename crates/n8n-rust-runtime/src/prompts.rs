//! The prompt files: the depth-1-heading markdown format the flows' `.md`
//! sources use, its `$var` template compilation, and the two stores that
//! hand parsed files to a flow — embedded-at-build-time and read-from-disk.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde_json::Value;

/// One section of a prompt file: a `prompt` fence's text or a parsed `json`
/// fence.
#[derive(Debug, Clone, PartialEq)]
pub enum PromptSection {
    Text(String),
    Json(Value),
}

/// A parsed prompt file: heading → section.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PromptFile(HashMap<String, PromptSection>);

/// Why parsing or looking up a prompt failed. The messages mirror the
/// TypeScript runtime's, since flows surface them verbatim in errors.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PromptError {
    message: String,
}

impl PromptError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The bare message, for wrapping into a node-attributed [`crate::error::FlowError`].
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Builds an error from outside this module (the stores' callers wrap
    /// their own messages the same text format).
    pub fn other(message: impl Into<String>) -> Self {
        Self::new(message)
    }
}

impl PromptFile {
    /// A section's text, or the same error the TypeScript runtime raises for
    /// a missing heading.
    pub fn text(&self, heading: &str) -> Result<&str, PromptError> {
        match self.0.get(heading) {
            Some(PromptSection::Text(text)) => Ok(text),
            Some(PromptSection::Json(_)) => Err(PromptError::new(format!(
                "Prompt '{heading}' is not a text section"
            ))),
            None => Err(PromptError::new("Prompt is required")),
        }
    }

    /// A section's parsed JSON.
    pub fn json(&self, heading: &str) -> Result<&Value, PromptError> {
        match self.0.get(heading) {
            Some(PromptSection::Json(value)) => Ok(value),
            Some(PromptSection::Text(_)) => Err(PromptError::new(format!(
                "Prompt '{heading}' is not a json section"
            ))),
            None => Err(PromptError::new("Prompt is required")),
        }
    }

    pub fn headings(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

/// Parses markdown prompt text into heading → section, mirroring the
/// TypeScript parser's rules: a depth-1 heading whose first child is text,
/// followed (across blank lines only) by a `prompt` or `json` code fence.
/// The fence body is the content lines joined with `\n` — the remark code
/// node value, which never includes the closing fence's line ending.
pub fn parse(md: &str) -> Result<PromptFile, PromptError> {
    let lines: Vec<&str> = md.lines().collect();
    if count_block_nodes(&lines) < 2 {
        return Err(PromptError::new("No prompts found in the markdown text"));
    }
    let mut file = PromptFile::default();
    let mut index = 0;

    while index < lines.len() {
        let Some(title) = heading_title(lines[index]) else {
            index += 1;
            continue;
        };
        // Only blank lines may sit between the heading and its fence: in the
        // markdown AST they produce no node, so the heading and the code
        // block stay adjacent children.
        let mut fence = index + 1;
        while fence < lines.len() && lines[fence].trim().is_empty() {
            fence += 1;
        }
        let Some(kind) = fence_section_kind(lines.get(fence).copied()) else {
            index += 1;
            continue;
        };
        // The body runs to the closing fence — a line of three or more
        // backticks — or, when the fence never closes, to the end of the
        // document, like remark's code block.
        let mut end = lines.len();
        if let Some(found) = lines[(fence + 1)..]
            .iter()
            .position(|line| is_closing_fence(line))
        {
            end = fence + 1 + found;
        }
        let body = lines[(fence + 1)..end].join("\n");
        // The TypeScript parser keeps a section only when the block content
        // is truthy, so an empty body drops the section (without failing:
        // the document still has its two block nodes).
        if !body.is_empty() {
            let section = match kind {
                SectionKind::Text => PromptSection::Text(body),
                SectionKind::Json => match serde_json::from_str(&body) {
                    Ok(value) => PromptSection::Json(value),
                    Err(error) => {
                        return Err(PromptError::new(format!(
                            "Invalid JSON in block \"{title}\": {error}"
                        )));
                    }
                },
            };
            file.0.insert(title.to_string(), section);
        }
        index = end + 1;
    }

    Ok(file)
}

enum SectionKind {
    Text,
    Json,
}

/// The document's block-node count, for the TypeScript parser's "fewer than
/// two nodes" error: each heading, code fence or paragraph is one node, and
/// blank lines produce none.
fn count_block_nodes(lines: &[&str]) -> usize {
    let mut count = 0;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line.trim().is_empty() {
            index += 1;
            continue;
        }
        if is_fence_opener(line) {
            index += 1;
            while index < lines.len() && !is_closing_fence(lines[index]) {
                index += 1;
            }
            index += 1;
        } else {
            index += 1;
        }
        count += 1;
    }
    count
}

/// A code fence opening at column 0.
fn is_fence_opener(line: &str) -> bool {
    line.starts_with("```")
}

/// The title of a depth-1 heading whose first inline child is a text node —
/// the only headings the parser accepts. The title is the heading's leading
/// text run, cut at the first inline construct (emphasis, code, links,
/// escapes); a heading that *opens* with one has no leading text child and
/// is not a title. Trailing whitespace is stripped only when the text runs
/// to the heading's end, like the markdown AST's text node.
fn heading_title(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("# ")?;
    let cut = rest
        .find(['*', '_', '`', '[', '\\'])
        .or_else(|| rest.find("!["));
    let title = match cut {
        // The heading opens with formatting: its first child is not text.
        Some(0) => return None,
        Some(i) => &rest[..i],
        None => rest.trim_end(),
    };
    if title.is_empty() { None } else { Some(title) }
}

/// The section kind of a code fence opening line, if it is a `prompt` or
/// `json` fence. The language is the first word of the info string.
fn fence_section_kind(line: Option<&str>) -> Option<SectionKind> {
    let rest = line?.strip_prefix("```")?;
    let lang = rest.split_whitespace().next()?;
    match lang {
        "prompt" => Some(SectionKind::Text),
        "json" => Some(SectionKind::Json),
        _ => None,
    }
}

/// A closing code fence: three or more backticks at column 0 (the opening
/// fence is at column 0, so CommonMark requires the closing one there too)
/// with nothing but whitespace after.
fn is_closing_fence(line: &str) -> bool {
    let trimmed = line.trim_end();
    trimmed.len() >= 3 && trimmed.chars().all(|c| c == '`')
}

/// Whether a JSON object is one of the runtime's value markers (NaN, the
/// infinities, undefined) — the values that are JS primitives in n8n and
/// render through `String()` in templates.
fn is_runtime_marker(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    matches!(
        map.keys().next().map(String::as_str),
        Some("$nan") | Some("$inf") | Some("$undefined")
    ) && map.len() == 1
}

/// The `mdCompile` port: replaces `$name` variables using the values found
/// in `vars`, first match wins.
///
/// - a missing variable is an error (`Missing variable: <name>`)
/// - `Value::Null` leaves the `$name` in the text as is
/// - a string replaces with itself
/// - a number goes through `js_string` (JS `String(number)`; integers print
///   without a decimal point)
/// - an object or array becomes compact JSON, with insertion-ordered keys
pub fn compile(template: &str, vars: &[(&str, Value)]) -> Result<String, PromptError> {
    if template.trim().is_empty() {
        return Err(PromptError::new("Prompt is required"));
    }
    let variable = regex::Regex::new(r"\$([a-zA-Z0-9_]+)").expect("static regex");
    let mut out = String::with_capacity(template.len());
    let mut last = 0;
    for capture in variable.captures_iter(template) {
        let whole = capture.get(0).expect("group 0 is the whole match");
        let name = capture
            .get(1)
            .expect("group 1 is the variable name")
            .as_str();
        let Some((_, value)) = vars.iter().find(|(key, _)| *key == name) else {
            return Err(PromptError::new(format!("Missing variable: {name}")));
        };
        out.push_str(&template[last..whole.start()]);
        match value {
            Value::Null => out.push_str(whole.as_str()),
            Value::String(text) => out.push_str(text),
            Value::Number(number) => {
                out.push_str(&crate::js::js_string(number.as_f64().unwrap_or(f64::NAN)))
            }
            // The runtime markers (NaN, the infinities, undefined) are JS
            // numbers/undefined in n8n — `typeof NaN === "number"` — so they
            // render through `String()`, not the object branch.
            Value::Object(_) if is_runtime_marker(value) => {
                out.push_str(&crate::js::json_to_string(value))
            }
            other => out.push_str(&serde_json::to_string(other).expect("plain JSON serializes")),
        }
        last = whole.end();
    }
    out.push_str(&template[last..]);
    Ok(out)
}

/// Where a run's prompt files come from. The same `"parcel.md"` naming scheme
/// the flow inputs carry: a missing file is the store's error to raise.
pub trait PromptStore: Send + Sync {
    fn file(&self, name: &str) -> Result<Arc<PromptFile>, PromptError>; // "parcel.md"
}

/// The store for prompts compiled into the binary: each source is parsed
/// once when the store is built, so a broken file fails the build-time or
/// startup-time call instead of a mid-flow lookup.
#[derive(Debug, Clone)]
pub struct EmbeddedPrompts {
    files: HashMap<String, Arc<PromptFile>>,
}

impl EmbeddedPrompts {
    /// Parses every `(name, markdown)` pair. One bad file fails the whole
    /// store, like a broken prompt file fails the startup probe.
    pub fn new(sources: &[(&str, &str)]) -> Result<Self, PromptError> {
        let mut files = HashMap::new();
        for (name, md) in sources {
            let parsed = parse(md).map_err(|error| {
                PromptError::new(format!("failed to parse prompt file '{name}': {error}"))
            })?;
            files.insert((*name).to_string(), Arc::new(parsed));
        }
        Ok(Self { files })
    }
}

impl PromptStore for EmbeddedPrompts {
    fn file(&self, name: &str) -> Result<Arc<PromptFile>, PromptError> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| PromptError::new(format!("File not found: {name}")))
    }
}

/// The store for prompts read off disk: parses on first access, then caches
/// per file, re-parsing only when the file's mtime moves. This is the CLI's
/// loader behaviour — prompt edits apply without a rebuild.
pub struct FsPrompts {
    dir: PathBuf,
    cache: Mutex<HashMap<String, (SystemTime, Arc<PromptFile>)>>,
}

impl FsPrompts {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cache: Mutex::new(HashMap::new()),
        }
    }
}

impl PromptStore for FsPrompts {
    fn file(&self, name: &str) -> Result<Arc<PromptFile>, PromptError> {
        let denied = || PromptError::new("Prompt path outside configured root");
        if name.contains([':', '\\']) || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(denied());
        }
        let root = self.dir.canonicalize().map_err(|_| denied())?;
        let path = root
            .join(name)
            .canonicalize()
            .map_err(|_| PromptError::new(format!("File not found: {name}")))?;
        if !path.starts_with(&root) {
            return Err(denied());
        }
        let metadata = std::fs::metadata(&path)
            .map_err(|_| PromptError::new(format!("File not found: {name}")))?;
        let mtime = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let mut cache = self.cache.lock().expect("prompt cache lock");
        if let Some((cached_mtime, file)) = cache.get(name)
            && *cached_mtime == mtime
        {
            return Ok(file.clone());
        }
        let md = std::fs::read_to_string(&path)
            .map_err(|_| PromptError::new(format!("File not found: {name}")))?;
        let parsed = parse(&md).map_err(|error| {
            PromptError::new(format!("failed to parse prompt file '{name}': {error}"))
        })?;
        let file = Arc::new(parsed);
        cache.insert(name.to_string(), (mtime, file.clone()));
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn file_of(md: &str) -> PromptFile {
        parse(md).expect("parses")
    }

    #[test]
    fn parses_prompt_and_json_sections() {
        let file =
            file_of("# Title\n```prompt\nHello\nworld\n```\n\n# Data\n```json\n{\"a\": 1}\n```\n");
        assert_eq!(file.text("Title").expect("text section"), "Hello\nworld");
        assert_eq!(file.json("Data").expect("json section"), &json!({"a": 1}));
    }

    #[test]
    fn blank_lines_between_heading_and_fence_are_kept() {
        // In the markdown AST blank lines produce no block node, so the
        // heading and the fence stay adjacent children — the TS parser (and
        // every test fixture) writes them this way.
        let file = file_of("# Title\n\n```prompt\nHello\n```\n");
        assert_eq!(file.text("Title").expect("text section"), "Hello");
    }

    #[test]
    fn crlf_line_endings_parse_like_unix() {
        let file = file_of("# Title\r\n\r\n```prompt\r\nbody\r\n```\r\n");
        assert_eq!(file.text("Title").expect("text section"), "body");
    }

    #[test]
    fn two_block_nodes_with_no_sections_parse_to_empty() {
        // The "no prompts" error is structural: fewer than two block nodes.
        // A heading plus a fence of another language is two nodes, so it
        // parses (to nothing) instead of failing — the bold-title case in
        // the TS tests is the same shape.
        let file = file_of("# **Bold** title\n```prompt\nignored\n```");
        assert_eq!(file.headings().collect::<Vec<_>>(), Vec::<&str>::new());
    }

    #[test]
    fn fewer_than_two_block_nodes_is_an_error() {
        assert!(parse("# only a heading").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn heading_without_fence_is_skipped() {
        let file = file_of("# Orphan\nsome text\n\n# Real\n```prompt\nx\n```\n");
        assert!(file.text("Orphan").is_err());
        assert_eq!(file.text("Real").expect("text section"), "x");
    }

    #[test]
    fn depth_two_heading_is_not_a_title() {
        let file = file_of("## not depth 1\n```prompt\nignored\n```\n# Real\n```js\nx\n```\n");
        assert!(file.text("not depth 1").is_err());
        assert!(file.text("Real").is_err());
    }

    #[test]
    fn heading_opening_with_formatting_is_not_a_title() {
        // `# **Bold** title`: the heading's first inline child is emphasis,
        // not text, so there is no title and no section is recorded.
        let file = file_of("# **Bold** title\n```prompt\nignored\n```");
        assert_eq!(file.headings().collect::<Vec<_>>(), Vec::<&str>::new());
    }

    #[test]
    fn heading_title_cuts_at_inline_constructs() {
        // `# Title *emph*`: the title is the leading text run, cut at the
        // emphasis. The trailing space is part of the text node, exactly as
        // the TypeScript parser reads `children[0].value`.
        let file = file_of("# Title *emph*\n```prompt\nx\n```\n");
        assert_eq!(file.text("Title ").expect("text section"), "x");
        assert!(file.text("Title").is_err());
    }

    #[test]
    fn unclosed_fence_takes_the_whole_rest() {
        // remark's code block runs to EOF when the fence never closes.
        let file = file_of("# Title\n```prompt\nfirst\nsecond\n");
        assert_eq!(file.text("Title").expect("text section"), "first\nsecond");
    }

    #[test]
    fn invalid_json_is_an_error() {
        let error =
            parse("# Data\n```json\n{not json}\n```\n").expect_err("invalid JSON must fail");
        assert!(
            error
                .message()
                .starts_with("Invalid JSON in block \"Data\""),
            "got: {}",
            error.message()
        );
    }

    #[test]
    fn empty_file_is_an_error() {
        let error = parse("").expect_err("no prompts");
        assert_eq!(error.message(), "No prompts found in the markdown text");
    }

    #[test]
    fn empty_prompt_template_is_an_error() {
        let error = compile("  ", &[]).expect_err("empty template");
        assert_eq!(error.message(), "Prompt is required");
    }

    #[test]
    fn compile_missing_variable_is_an_error() {
        let error = compile("Hello $name", &[]).expect_err("missing variable");
        assert_eq!(error.message(), "Missing variable: name");
    }

    #[test]
    fn compile_null_leaves_placeholder() {
        let out = compile("Hello $name", &[("name", Value::Null)]).expect("compiles");
        assert_eq!(out, "Hello $name");
    }

    #[test]
    fn compile_number_uses_js_string() {
        let out = compile("Age $age", &[("age", json!(22))]).expect("compiles");
        assert_eq!(out, "Age 22");
    }

    #[test]
    fn compile_object_keeps_key_order() {
        // preserve_order must keep the insertion order.
        let out =
            compile("Ans $answers", &[("answers", json!({"z": 1, "a": 2}))]).expect("compiles");
        assert_eq!(out, "Ans {\"z\":1,\"a\":2}");
    }

    #[test]
    fn compile_first_variable_wins() {
        let out =
            compile("$x", &[("x", json!("first")), ("x", json!("second"))]).expect("compiles");
        assert_eq!(out, "first");
    }

    #[test]
    fn embedded_prompts_serves_and_rejects_names() {
        let store = EmbeddedPrompts::new(&[("a.md", "# H\n```prompt\nx\n```\n")])
            .expect("valid source parses");
        let file = store.file("a.md").expect("serves the named file");
        assert_eq!(file.text("H").expect("text section"), "x");
        let error = store.file("missing.md").expect_err("not embedded");
        assert_eq!(error.message(), "File not found: missing.md");
    }

    #[test]
    fn embedded_prompts_one_broken_file_fails_the_store() {
        let error = EmbeddedPrompts::new(&[("bad.md", "no sections here")])
            .expect_err("a broken file fails the whole store");
        assert!(
            error
                .message()
                .contains("failed to parse prompt file 'bad.md'"),
            "got: {}",
            error.message()
        );
    }

    /// A unique temp dir per test, so parallel tests never share files.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flows-runtime-prompts-{}-{}",
            tag,
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write(path: &Path, contents: &str) {
        std::fs::write(path, contents).expect("write prompt file");
    }

    #[test]
    fn fs_prompts_reads_parses_and_caches() {
        let dir = temp_dir("read");
        write(&dir.join("a.md"), "# H\n```prompt\nx\n```\n");
        let store = FsPrompts::new(&dir);
        assert_eq!(
            store
                .file("a.md")
                .expect("reads and parses")
                .text("H")
                .expect("text section"),
            "x"
        );
        // Cached read: same Arc contents even after the file changes on
        // disk but the mtime is not observed to move — hard to force without
        // sleeping; the edit test below covers invalidation instead.
        let error = store.file("nope.md").expect_err("missing file");
        assert_eq!(error.message(), "File not found: nope.md");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fs_prompts_reparses_when_mtime_moves() {
        let dir = temp_dir("mtime");
        let path = dir.join("a.md");
        write(&path, "# H\n```prompt\nfirst\n```\n");
        let store = FsPrompts::new(&dir);
        assert_eq!(
            store
                .file("a.md")
                .expect("first version")
                .text("H")
                .expect("text section"),
            "first"
        );
        // Rewrite with different content. Most filesystems give the new
        // file a distinct mtime; the short sleep makes a same-timestamp
        // collision (same-mtime different-content) practically impossible.
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&path, "# H\n```prompt\nsecond\n```\n");
        assert_eq!(
            store
                .file("a.md")
                .expect("re-read")
                .text("H")
                .expect("text section"),
            "second",
            "a changed mtime must re-parse the file"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
