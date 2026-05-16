//! Themed factories on `SemanticError`. Each submodule declares an
//! `impl SemanticError` block; collectively they replace the
//! 47-factory monolith that used to live in `error.rs`.
//!
//! Rust merges these `impl` blocks at compile time — callers keep
//! using `SemanticError::name(...)` and don't see the split.

mod access;
mod arith;
mod bounds;
mod concurrency;
mod exception;
mod flow;
pub mod internal;
mod name;
mod ownership;
pub mod pattern;
mod types;
mod unsupported;
