//! Common domain types and utilities — Layer 1 (L1 DOMAIN).
//!
//! Shared across all compiler phases with zero dependencies.
//! No side effects, no I/O, no infrastructure coupling.

pub mod abi;
pub mod node_id;
pub mod source;
pub mod span;
pub mod stdlib;

pub use abi::resolve_symbol;
pub use node_id::NodeId;
pub use source::{Location, SourceFile, SourceId, SourceMap};
pub use span::Span;
pub use stdlib::{is_prelude_name, PRELUDE_FREE_FUNCTIONS, STDLIB_MODULES};
