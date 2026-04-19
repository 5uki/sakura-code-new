//! CLI error type (slim Phase 0 scaffold).

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CliError {
    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),
}
