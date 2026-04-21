/// Unique identifier for each AST node.
/// Assigned sequentially by the parser via its own counter.
/// NodeId is a pure immutable value type; the parser manages the counter separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    pub fn new(id: u32) -> NodeId {
        NodeId(id)
    }

    /// Sentinel value for synthetic/placeholder nodes (tests and codegen-generated nodes).
    pub fn synthetic() -> NodeId {
        NodeId(u32::MAX)
    }

    /// Extract the raw numeric value.
    pub fn raw(&self) -> u32 {
        self.0
    }

    /// Returns true if this is a synthetic placeholder node.
    pub fn is_synthetic(&self) -> bool {
        self.0 == u32::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_node_id_creation() {
        let id = NodeId::new(42);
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
}
