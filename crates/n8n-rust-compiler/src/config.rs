use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Allowed input field names per flow, from the consumer's API. A missing
/// flow key means no extra fields; the map is ordered so diagnostics and
/// serialized configs stay deterministic.
pub type Inputs = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Flow slugs to skip entirely.
    #[serde(default)]
    pub skip: Vec<String>,
    /// Allowed input field names per flow, from the consumer's API.
    #[serde(default)]
    pub inputs: Inputs,
    /// Known chat models in the flow compiler configuration.
    #[serde(default, rename = "knownModels")]
    pub known_models: Option<Vec<String>>,
    /// Known image models (mirrors SupportedImageModels).
    #[serde(default, rename = "knownImageModels")]
    pub known_image_models: Option<Vec<String>>,
    /// Field-type overrides for the generated inputs struct: field name →
    /// "string" | "number" | "boolean" | "json".
    #[serde(default, rename = "inputTypes")]
    pub input_types: BTreeMap<String, BTreeMap<String, String>>,
}

pub const DEFAULT_CONFIG: Config = Config {
    skip: Vec::new(),
    inputs: BTreeMap::new(),
    known_models: None,
    known_image_models: None,
    input_types: BTreeMap::new(),
};

/// Loads and validates the config file; a missing path → defaults.
///
/// The two failure texts match the TypeScript loader's, since the CLI
/// prints them verbatim: malformed JSON is "not valid JSON", a well-formed
/// document with wrong-typed fields is "invalid".
pub fn load_config(path: Option<&str>) -> Result<Config, String> {
    let Some(path) = path else {
        return Ok(DEFAULT_CONFIG.clone());
    };
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("Cannot read config file '{path}': {e}"))?;
    match serde_json::from_str::<Config>(&raw) {
        Ok(config) => Ok(config),
        Err(error) if matches!(error.classify(), serde_json::error::Category::Syntax) => {
            Err(format!("Config file '{path}' is not valid JSON: {error}"))
        }
        Err(error) => Err(format!("Config file '{path}' is invalid: {error}")),
    }
}
