//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L0), axle_diagnostics (L0).
//!
//! Abstract Syntax Tree definitions for Axle language.
//!
//! This crate defines all AST node types and fundamental types used throughout
//! the compiler pipeline.

pub mod declaration;
pub mod expression;
pub mod pattern;
pub mod program;
pub mod statement;
pub mod types;
pub mod visitor;

// Re-export commonly used types
pub use axle_common::{DataInit, NodeId, VectorizeHint};
pub use axle_diagnostics::Span;
// Tokens are NOT re-exported here: making `axle_ast` (L1) depend on
// `axle_lexer` (L2) would be a layer violation flagged by
// `tools/watchdogs/check_layers.sh`. Downstream callers must import tokens
// directly from `axle_lexer`.
