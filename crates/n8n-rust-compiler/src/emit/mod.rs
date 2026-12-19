//! The Rust emitter: a printer over the IR with no n8n knowledge —
//! deterministic (IR order, no hash-map iteration), every expression's
//! original text preserved as comments, and the generated files carrying
//! only the lint allows straight-line code needs.

pub mod expr;
pub mod flow;
pub mod identifiers;
pub mod package;
