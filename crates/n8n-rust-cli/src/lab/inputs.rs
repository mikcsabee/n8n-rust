use n8n_rust_runtime::contract::InputContract;
use serde_json::{Map, Value};

/// Keep workflow inputs from the lab's evaluated declarations.
pub(crate) fn for_contract(
    declarations: &Map<String, Value>,
    contract: &InputContract,
) -> (Map<String, Value>, Vec<String>) {
    let mut inputs = Map::new();
    let mut ignored = Vec::new();
    for (name, value) in declarations {
        if contract.fields.iter().any(|field| field.name == *name) {
            inputs.insert(name.clone(), value.clone());
        } else {
            ignored.push(name.clone());
        }
    }
    (inputs, ignored)
}
