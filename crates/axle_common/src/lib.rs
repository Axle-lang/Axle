//! Common domain types and utilities — Layer 1 (L1 DOMAIN).
//!
//! Shared across all compiler phases with zero dependencies.
//! No side effects, no I/O, no infrastructure coupling.

pub mod abi;
pub mod node_id;
pub mod span;
pub mod stdlib;

pub use abi::resolve_symbol;
pub use node_id::NodeId;
pub use span::Span;
pub use stdlib::STDLIB_MODULES;

/// A span byte-offset used as a key into the type map.
///
/// This is the `span.start` field from [`Span`], which uniquely
/// identifies an expression node within a single source file.
/// Using a newtype prevents accidental confusion with raw numeric values.
///
/// The inner `u32` is private to enforce the semantic invariant that only
/// valid span start offsets (obtained from parsed expressions) are used as keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeKey(u32);

impl NodeKey {
    /// Create a new node key from a span start offset.
    ///
    /// This is the only public way to construct a `NodeKey`, ensuring that
    /// keys come from actual expression spans rather than arbitrary values.
    pub fn new(offset: u32) -> Self {
        Self(offset)
    }

    /// Extract the inner span start offset for use in type maps or lookups.
    pub fn raw(self) -> u32 {
        self.0
    }
}
