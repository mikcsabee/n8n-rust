//! The CLI's one error type: everything a command can fail with, printed to
//! stderr before the exit code 1.

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// A plain message, the `throw new Error(…)` cases.
    #[error("{0}")]
    Message(String),
    /// I/O on the config, the lab files or the results file.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// JSON parse/serialize of the config or the n8n webhook responses.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The n8n engine's HTTP transport.
    #[error("{0}")]
    Http(String),
}

impl CliError {
    pub fn message(message: impl Into<String>) -> Self {
        CliError::Message(message.into())
    }
}
