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

/// Centralised runtime error message strings.
///
/// All hard-coded exception messages in native/*.rs files should
/// reference these constants so the strings stay single-sourced
/// (easier testing, future i18n, consistent phrasing).
pub mod msg {
    pub const CHANNEL_CLOSED: &str = "channel closed";
    pub const STREAM_ALREADY_CLOSED: &str = "stream already closed";
    pub const NEGATIVE_INDEX: &str = "negative index";
    pub const ARGV_OUT_OF_RANGE: &str = "argv index out of range";

    pub fn invalid_handle_for(class: &str) -> String {
        format!("invalid {} handle", class)
    }
    pub fn substring_out_of_range(start: i32, end: i32, len: usize) -> String {
        format!(
            "substring({}, {}) out of range for string of length {}",
            start, end, len
        )
    }
    pub fn parse_failed(kind: &str, input: &str, err: &str) -> String {
        format!("{}({:?}): {}", kind, input, err)
    }
}
