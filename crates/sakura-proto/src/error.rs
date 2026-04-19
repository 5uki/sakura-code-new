//! Cross-boundary error types.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("invalid payload: {0}")]
    InvalidPayload(String),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}
