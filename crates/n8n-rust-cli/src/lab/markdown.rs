//! The lab Markdown parser uses pulldown-cmark. Every heading
//! starts a section; a ```` ```globals ```` block makes the global section,
//! a ```` ```vars ```` block a test, a ```` ```prompt ```` block the legacy
//! prompt. Tables are `Field | Expectation [| Check]` and are validated at
//! parse time — the same error messages.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::error::CliError;

/// What a section's code block declares it as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionType {
    Global,
    Test,
    /// No vars/globals block yet — the section is dropped.
    Unknown,
}

/// One parsed section: the global preamble or one test.
#[derive(Debug, Clone)]
pub struct LabTest {
    pub r#type: SectionType,
    pub title: String,
    pub valid_test: bool,
    pub vars: Option<String>,
    pub globals: Option<String>,
    /// The legacy judge prompt block, superseded by expectations.
    pub prompt: Option<String>,
    pub expectations: Option<Vec<LabExpectation>>,
}

/// One expectation table row.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LabExpectation {
    /// "score", "explanation", …
    pub field: String,
    /// "should be below 30"
    pub expectation: String,
    /// "value" | "semantic"
    pub check: String,
}

/// The parse errors, mirroring the TS messages (they flow into flows-ui).
#[derive(Debug, thiserror::Error)]
pub enum LabParseError {
    #[error("Lab test '{title}': expectations table must have a header and at least one row.")]
    TableTooShort { title: String },
    #[error(
        "Lab test '{title}': expectations table header must be 'Field | Expectation'{hint}, got '{header}'."
    )]
    BadHeader {
        title: String,
        hint: String,
        header: String,
    },
    #[error(
        "Lab test '{title}': expectations table row '{row}' has {count} column(s), expected {expected}."
    )]
    RowTooShort {
        title: String,
        row: String,
        count: usize,
        expected: usize,
    },
    #[error("Lab test '{title}': expectations table row has an empty field name.")]
    EmptyField { title: String },
    #[error("Lab test '{title}': expectation for field '{field}' is empty.")]
    EmptyExpectation { title: String, field: String },
    #[error(
        "Lab test '{title}': unknown check '{check}' for field '{field}' (expected 'value' or 'semantic')."
    )]
    UnknownCheck {
        title: String,
        check: String,
        field: String,
    },
    #[error(
        "Lab test '{title}': duplicate expectation row '{field} | {expectation}' in expectations table."
    )]
    DuplicateRow {
        title: String,
        field: String,
        expectation: String,
    },
    #[error(
        "Lab test '{title}': cannot parse value predicate for field '{field}': '{expectation}'. Supported phrasings: \"below N\", \"above N\", \"should be N\", \"high, above N\", \"low, below N\", \"empty or undefined\"."
    )]
    BadValuePredicate {
        title: String,
        field: String,
        expectation: String,
    },
}

/// Parses the lab file of one flow into its sections. Headings without a
/// recognized block stay "unknown" and are dropped, as in the TS parser.
pub fn process_lab(text: &str) -> Result<Vec<LabTest>, LabParseError> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    let parser = Parser::new_ext(text, options);

    let mut sections: Vec<LabTest> = Vec::new();
    let mut current: Option<LabTest> = None;
    let mut in_code: Option<(String, String)> = None; // (lang, buffer)
    let mut table_cells: Vec<Vec<String>> = Vec::new();
    let mut in_table = false;
    let mut in_heading = false;
    let mut cell = String::new();
    let mut row: Vec<String> = Vec::new();

    for event in parser {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match &kind {
                    pulldown_cmark::CodeBlockKind::Indented => String::new(),
                    pulldown_cmark::CodeBlockKind::Fenced(lang) => lang.to_string(),
                };
                in_code = Some((lang, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let (Some((lang, buffer)), Some(section)) = (in_code.take(), current.as_mut()) {
                    apply_code_block(section, &lang, &buffer);
                }
            }
            Event::Text(text) => {
                if let Some((_, buffer)) = &mut in_code {
                    buffer.push_str(&text);
                } else if in_table || in_heading {
                    // Table cells and heading titles accumulate into `cell`.
                    cell.push_str(&text);
                }
            }
            Event::Start(Tag::Heading { .. }) => {
                // A heading ends the previous section, like the TS parser's
                // push-and-reset.
                if let Some(done) = current.take() {
                    sections.push(done);
                }
                current = Some(LabTest {
                    r#type: SectionType::Unknown,
                    title: String::new(),
                    valid_test: false,
                    vars: None,
                    globals: None,
                    prompt: None,
                    expectations: None,
                });
                in_heading = true;
                cell = String::new();
            }
            Event::End(TagEnd::Heading(_)) => {
                in_heading = false;
                let title = cell.trim().to_string();
                cell = String::new();
                if let Some(section) = &mut current {
                    section.title = title;
                }
            }
            Event::Start(Tag::Table(_)) => {
                in_table = true;
                table_cells.clear();
                row.clear();
                cell.clear();
            }
            Event::End(TagEnd::Table) => {
                in_table = false;
                if let Some(section) = &mut current {
                    if section.r#type == SectionType::Test {
                        let expectations = parse_expectations_table(
                            std::mem::take(&mut table_cells),
                            &section.title,
                        )?;
                        section.expectations = Some(expectations);
                    } else {
                        tracing::warn!(target: "flows", "expectations table outside a test section, ignoring");
                    }
                }
                table_cells.clear();
            }
            Event::Start(Tag::TableCell) => {
                cell.clear();
            }
            Event::End(TagEnd::TableCell) => {
                row.push(cell.trim().to_string());
                cell.clear();
            }
            Event::Start(Tag::TableRow) | Event::Start(Tag::TableHead) => {
                row.clear();
            }
            // The header row ends with TableHead, the body rows with
            // TableRow; both are table rows to the parser.
            Event::End(TagEnd::TableRow) | Event::End(TagEnd::TableHead) => {
                table_cells.push(std::mem::take(&mut row));
            }
            _ => {}
        }
    }
    if let Some(done) = current.take() {
        sections.push(done);
    }

    // Sections without a recognized block are dropped; valid_test marks the
    // ones the UI offers to run.
    let mut result: Vec<LabTest> = sections
        .into_iter()
        .filter(|section| section.r#type != SectionType::Unknown)
        .collect();
    for section in &mut result {
        if section.r#type == SectionType::Test
            && section.vars.is_some()
            && (section
                .expectations
                .as_ref()
                .is_some_and(|expectations| !expectations.is_empty())
                || section
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| !prompt.is_empty()))
        {
            section.valid_test = true;
        }
    }
    Ok(result)
}

/// A code block's contribution to the current section.
fn apply_code_block(section: &mut LabTest, lang: &str, buffer: &str) {
    let value = buffer.trim_end_matches('\n').to_string();
    match lang {
        "globals" if section.r#type == SectionType::Unknown => {
            section.r#type = SectionType::Global;
            section.globals = Some(value);
        }
        "vars" if section.r#type == SectionType::Unknown => {
            section.r#type = SectionType::Test;
            section.vars = Some(value);
        }
        "prompt" if section.r#type == SectionType::Test && section.prompt.is_none() => {
            section.prompt = Some(value);
        }
        _ => tracing::warn!(target: "flows", "unable to process code block '{lang}'"),
    }
}

/// The GFM table rows (first row is the header) into expectation rows.
fn parse_expectations_table(
    rows: Vec<Vec<String>>,
    title: &str,
) -> Result<Vec<LabExpectation>, LabParseError> {
    if rows.len() < 2 {
        return Err(LabParseError::TableTooShort {
            title: title.to_string(),
        });
    }

    let header: Vec<String> = rows[0].iter().map(|h| h.to_lowercase()).collect();
    if header.first().map(String::as_str) != Some("field")
        || header.get(1).map(String::as_str) != Some("expectation")
    {
        let hint = if header.len() > 2 { " | 'Check'" } else { "" };
        return Err(LabParseError::BadHeader {
            title: title.to_string(),
            hint: hint.to_string(),
            header: rows[0].join(" | "),
        });
    }

    let has_check_column = header.len() > 2 && header[2] == "check";
    if header.len() > 2 && !has_check_column {
        // The TS parser rejects the unexpected third column; the message
        // names it.
        return Err(LabParseError::BadHeader {
            title: title.to_string(),
            hint: format!(" (unexpected third column '{}')", rows[0][2]),
            header: rows[0].join(" | "),
        });
    }

    let expected_cells = if has_check_column { 3 } else { 2 };
    let mut expectations: Vec<LabExpectation> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for row in &rows[1..] {
        // Skip empty rows (a row of empty cells), as the TS parser does.
        if row.is_empty() || (row.len() == 1 && row[0].trim().is_empty()) {
            continue;
        }
        if row.len() < expected_cells {
            return Err(LabParseError::RowTooShort {
                title: title.to_string(),
                row: row.join(" | "),
                count: row.len(),
                expected: expected_cells,
            });
        }
        let field = row[0].trim().to_string();
        let expectation = row[1].trim().to_string();
        let check = if has_check_column {
            row[2].trim().to_lowercase()
        } else {
            "semantic".to_string()
        };
        if field.is_empty() {
            return Err(LabParseError::EmptyField {
                title: title.to_string(),
            });
        }
        if expectation.is_empty() {
            return Err(LabParseError::EmptyExpectation {
                title: title.to_string(),
                field,
            });
        }
        if check != "value" && check != "semantic" {
            return Err(LabParseError::UnknownCheck {
                title: title.to_string(),
                check,
                field,
            });
        }
        if check == "value" && validate_value_predicate(&field, &expectation).is_err() {
            return Err(LabParseError::BadValuePredicate {
                title: title.to_string(),
                field: field.clone(),
                expectation: expectation.clone(),
            });
        }
        let row_id = format!("{field}\u{0000}{expectation}");
        if !seen.insert(row_id) {
            return Err(LabParseError::DuplicateRow {
                title: title.to_string(),
                field,
                expectation,
            });
        }
        expectations.push(LabExpectation {
            field,
            expectation,
            check,
        });
    }
    Ok(expectations)
}

pub(crate) enum ValuePredicate {
    Equal(serde_json::Value),
    Below(f64),
    Above(f64),
    Empty,
}

impl ValuePredicate {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        use ValuePredicate::*;
        if let Ok(value) = serde_json::from_str(text) {
            return Some(Equal(value));
        }
        let phrase = text.trim().to_ascii_lowercase();
        let phrase = phrase.strip_prefix("should be ").unwrap_or(&phrase);
        if phrase == "empty or undefined" {
            return Some(Empty);
        }
        let phrase = phrase
            .strip_prefix("low, ")
            .or_else(|| phrase.strip_prefix("high, "))
            .unwrap_or(phrase);
        for (prefix, predicate) in [("below ", Below as fn(f64) -> Self), ("above ", Above)] {
            if let Some(number) = phrase.strip_prefix(prefix) {
                return number
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .map(predicate);
            }
        }
        if text.trim().to_ascii_lowercase().starts_with("should be ") {
            let literal = &text.trim()["should be ".len()..];
            return serde_json::from_str(literal).ok().map(Equal);
        }
        None
    }

    pub(crate) fn matches(&self, actual: Option<&serde_json::Value>) -> bool {
        use ValuePredicate::*;
        match self {
            Equal(expected) => actual == Some(expected),
            Below(limit) => actual
                .and_then(serde_json::Value::as_f64)
                .is_some_and(|n| n < *limit),
            Above(limit) => actual
                .and_then(serde_json::Value::as_f64)
                .is_some_and(|n| n > *limit),
            Empty => actual.is_none_or(|value| value.is_null() || value.as_str() == Some("")),
        }
    }
}

fn validate_value_predicate(field: &str, expectation: &str) -> Result<(), LabParseError> {
    ValuePredicate::parse(expectation)
        .map(|_| ())
        .ok_or_else(|| LabParseError::BadValuePredicate {
            title: String::new(),
            field: field.into(),
            expectation: expectation.into(),
        })
}

/// Errors carrying a title (everything the TS parser throws), for the
/// `lab parse` JSON.
impl LabParseError {
    pub fn title(&self) -> String {
        match self {
            LabParseError::TableTooShort { title }
            | LabParseError::BadHeader { title, .. }
            | LabParseError::RowTooShort { title, .. }
            | LabParseError::EmptyField { title }
            | LabParseError::EmptyExpectation { title, .. }
            | LabParseError::UnknownCheck { title, .. }
            | LabParseError::DuplicateRow { title, .. }
            | LabParseError::BadValuePredicate { title, .. } => title.clone(),
        }
    }
}

impl From<LabParseError> for CliError {
    fn from(error: LabParseError) -> Self {
        CliError::Message(error.to_string())
    }
}
