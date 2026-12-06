//! The stdlib's typed failures.
//!
//! # Pipeline role
//!
//! One enum every native shim answers with, so a caller reads a variant
//! rather than a string. Each variant carries the wording a raise will show
//! (the `#[error("…")]` text); nothing here reaches the operating system, and
//! nothing here formats a diagnostic a second time.
//!
//! # Entry / exit invariants
//!
//! Entry: a failure a native operation has already described.
//!
//! Exit: `Display` renders it, and the FFI shims turn that into the raise the
//! Axle side catches.

/// Result type alias for Axle operations
pub type AxleResult<T> = Result<T, AxleError>;

/// Standard error enum for stdlib operations
#[derive(Debug, thiserror::Error)]
pub enum AxleError {
    /// A socket, resolver or connection failure, already worded by the layer
    /// that met it.
    #[error("Network error: {0}")]
    Network(String),

    /// A thread or lock operation that did not complete.
    #[error("Threading error: {0}")]
    Threading(String),

    /// The operation failed and its exception is already in flight on this
    /// thread — the class and message the failing code raised, which is what a
    /// `catch` is written against. The raising helpers leave it as it is.
    #[error("the operation raised")]
    AlreadyRaised,
}
