//! Standard error types for Axle stdlib

use std::io;

/// Result type alias for Axle operations
pub type AxleResult<T> = Result<T, AxleError>;

/// Standard error enum for stdlib operations
#[derive(Debug, thiserror::Error)]
pub enum AxleError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),

    #[error("Network error: {0}")]
    Network(String),

    #[error("Threading error: {0}")]
    Threading(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),
}
