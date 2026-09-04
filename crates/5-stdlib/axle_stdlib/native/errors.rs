//! Standard error types for Axle stdlib

use std::io;

/// Result type alias for Axle operations
pub type AxleResult<T> = Result<T, AxleError>;

/// Standard error enum for stdlib operations
#[derive(Debug, thiserror::Error)]
pub enum AxleError {
    /// Not constructed anywhere by name: `net/`'s `?` converts an
    /// `io::Error` through this `#[from]`, and that is the crate's whole
    /// remaining use of it. The variant — and this file's one `std` edge —
    /// falls with `std::net`, not before it.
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
