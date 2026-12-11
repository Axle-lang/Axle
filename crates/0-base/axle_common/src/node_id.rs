//! The AST node identifier, the one id newtype `axle_common` owns.
//!
//! Entry: the parser mints it from its own counter. Exit: a plain value every
//! later phase copies and compares; no phase mints one.

/// Unique identifier for each AST node.
/// Assigned sequentially by the parser via its own counter.
/// NodeId is a pure immutable value type; the parser manages the counter separately.
///
/// Aligned with [`axle_hir_core::ids`]' newtype style (`pub u32` field +
/// `const fn new`) so every id in the project reads the same. The
/// [`raw`](Self::raw) accessor is a sugar for callers that prefer a
/// semantic name over the tuple field index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    /// Wrap a raw counter value. `u32::MAX` is reserved for
    /// [`Self::synthetic`]: a real node minted with it would be
    /// indistinguishable from a placeholder, so every consumer branching
    /// on [`Self::is_synthetic`] would misclassify it.
    pub const fn new(id: u32) -> NodeId {
        debug_assert!(
            id != u32::MAX,
            "u32::MAX is the synthetic-node sentinel; a real NodeId must not alias it"
        );
        NodeId(id)
    }

    /// Sentinel value for synthetic/placeholder nodes (tests and codegen-generated nodes).
    pub const fn synthetic() -> NodeId {
        NodeId(u32::MAX)
    }

    /// Extract the raw numeric value. Equivalent to `self.0`; both
    /// forms are supported so call sites can read whichever is
    /// clearer in context.
    pub const fn raw(&self) -> u32 {
        self.0
    }

    /// Returns true if this is a synthetic placeholder node.
    pub const fn is_synthetic(&self) -> bool {
        self.0 == u32::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_node_id_creation() {
        let id = NodeId::new(42);
        assert_eq!(id.0, 42);
        assert_eq!(id.raw(), 42);
    }

    #[test]
    fn test_node_id_equality() {
        let id1 = NodeId::new(5);
        let id2 = NodeId::new(5);
        let id3 = NodeId::new(6);
        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }

    #[test]
    fn test_node_id_ordering() {
        let id1 = NodeId::new(10);
        let id2 = NodeId::new(20);
        assert!(id1 < id2);
        assert!(id2 > id1);
    }

    #[test]
    fn test_node_id_synthetic_is_the_max_sentinel() {
        let s = NodeId::synthetic();
        assert_eq!(s.raw(), u32::MAX);
        assert!(s.is_synthetic());
        assert!(!NodeId::new(0).is_synthetic());
        assert!(!NodeId::new(u32::MAX - 1).is_synthetic());
    }

    #[test]
    #[should_panic(expected = "synthetic-node sentinel")]
    #[cfg(debug_assertions)]
    fn test_node_id_new_rejects_the_sentinel_value_in_debug() {
        let _ = NodeId::new(u32::MAX);
    }
}
