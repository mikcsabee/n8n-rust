//! Wire contracts shared by generated registries and consumers without a runner.
use crate::MessageError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct FlowMeta {
    pub slug: &'static str,
    pub id: &'static str,
    pub name: &'static str,
    pub source_sha256: &'static str,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    String,
    Number,
    Boolean,
    Json,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InputField {
    pub name: String,
    pub required: bool,
    pub ty: FieldType,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InputContract {
    pub defaults: Value,
    pub fields: Vec<InputField>,
}
impl InputContract {
    /// Validate the complete raw item, without supplying any missing fields.
    pub fn validate(&self, item: &Value) -> Result<(), MessageError> {
        let map = item
            .as_object()
            .ok_or_else(|| MessageError("Expected an input object".into()))?;
        for key in map.keys() {
            if !self.fields.iter().any(|f| &f.name == key) {
                return Err(MessageError(format!("Unknown input {key}")));
            }
        }
        for field in &self.fields {
            let Some(v) = map.get(&field.name) else {
                if field.required {
                    return Err(MessageError(format!("Missing input {}", field.name)));
                }
                continue;
            };
            if !field.required && v.is_null() {
                continue;
            }
            let valid = match field.ty {
                FieldType::String => v.is_string(),
                FieldType::Number => v.is_number(),
                FieldType::Boolean => v.is_boolean(),
                FieldType::Json => true,
            };
            if !valid {
                return Err(MessageError(format!(
                    "Expected {:?} for {}",
                    field.ty, field.name
                )));
            }
        }
        Ok(())
    }
    /// Apply overrides once, with the same shallow merge used by Inputs.
    pub fn resolve(&self, overrides: &Value) -> Result<Value, MessageError> {
        let mut item = self.defaults.clone();
        let map = item
            .as_object_mut()
            .ok_or_else(|| MessageError("Expected object defaults".into()))?;
        let patch = overrides
            .as_object()
            .ok_or_else(|| MessageError("Expected an input object".into()))?;
        map.extend(patch.clone());
        self.validate(&item)?;
        Ok(item)
    }
}
