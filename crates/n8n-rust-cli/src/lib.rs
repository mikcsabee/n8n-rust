pub mod batch;
pub mod cases;
pub mod compile;
pub mod engine;
pub mod error;
pub mod execution;
pub mod generate;
pub mod project;
mod publication;
pub mod recorder;
pub mod runner;
pub mod sync;
pub mod lab {
    pub(crate) mod inputs;
    pub(crate) mod judge;
    pub mod markdown;
    pub mod vars;
}
