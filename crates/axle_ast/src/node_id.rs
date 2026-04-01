/// Unique identifier for each AST node.
/// Assigned sequentially by the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    pub fn new(id: u32) -> NodeId {
        NodeId(id)
    }

    pub fn next_id(&mut self) -> NodeId {
        let id = *self;
        self.0 += 1;
        id
    }

    pub fn raw(&self) -> u32 {
        self.0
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
    fn test_node_id_next() {
        let mut id = NodeId::new(0);
        assert_eq!(id.next_id().raw(), 0);
        assert_eq!(id.next_id().raw(), 1);
        assert_eq!(id.next_id().raw(), 2);
    }

    #[test]
    fn test_node_id_equality() {
        let id1 = NodeId::new(5);
        let id2 = NodeId::new(5);
        let id3 = NodeId::new(6);
        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }
}
