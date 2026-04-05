//! Axle Common — Shared types for the compiler pipeline
//!
//! Defines `Span` and `NodeId` — primitive types shared across lexer, parser, and AST.

pub mod span;
pub mod node_id;

pub use span::Span;
pub use node_id::NodeId;
