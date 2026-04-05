//! Axle Common — Shared types for the compiler pipeline
//!
//! Defines `Span` and `NodeId` — primitive types shared across lexer, parser, and AST.

pub mod node_id;
pub mod span;

pub use node_id::NodeId;
pub use span::Span;
