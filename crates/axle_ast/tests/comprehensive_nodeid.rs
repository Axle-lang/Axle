use axle_ast::visitor::walk_pattern;
use axle_ast::*;


// ============================================================================
// NodeId Tests
// ============================================================================

#[test]
fn test_node_id_creation() {
    let id = NodeId::new(42);
    assert_eq!(id.raw(), 42);
}

#[test]
fn test_node_id_sequence() {
    let id1 = NodeId::new(0);
    let id2 = NodeId::new(1);
    let id3 = NodeId::new(99);
    assert!(id1.raw() < id2.raw());
    assert!(id2.raw() < id3.raw());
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

// ============================================================================
