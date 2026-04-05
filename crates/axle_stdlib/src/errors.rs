//! Standard error types for Axle stdlib

use std::fmt;
use std::io;

/// Result type alias for Axle operations
pub type AxleResult<T> = Result<T, AxleError>;

/// Standard error enum for stdlib operations
#[derive(Debug)]
pub enum AxleError {
    Io(io::Error),
    Network(String),
    Threading(String),
    NotFound(String),
    InvalidInput(String),
}

impl fmt::Display for AxleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "IO error: {}", e),
            Self::Network(msg) => write!(f, "Network error: {}", msg),
            Self::Threading(msg) => write!(f, "Threading error: {}", msg),
            Self::NotFound(msg) => write!(f, "Not found: {}", msg),
            Self::InvalidInput(msg) => write!(f, "Invalid input: {}", msg),
        }
    }
}

impl std::error::Error for AxleError {}

impl From<io::Error> for AxleError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
