use axle_ast::visitor::walk_pattern;
use axle_ast::*;

// ============================================================================
// Span Tests
// ============================================================================

#[test]
fn test_span_creation() {
    let span = Span::new(0, 10);
    assert_eq!(span.start(), 0);
    assert_eq!(span.end(), 10);
}

#[test]
fn test_span_length() {
    let span = Span::new(5, 15);
    assert_eq!(span.len(), 10);
}

#[test]
fn test_span_merge_adjacent() {
    let span1 = Span::new(0, 5);
    let span2 = Span::new(5, 10);
    let merged = span1.merge(span2);
    assert_eq!(merged.start(), 0);
    assert_eq!(merged.end(), 10);
}

#[test]
fn test_span_merge_overlapping() {
    let span1 = Span::new(0, 10);
    let span2 = Span::new(5, 15);
    let merged = span1.merge(span2);
    assert_eq!(merged.start(), 0);
    assert_eq!(merged.end(), 15);
}

#[test]
fn test_span_merge_non_adjacent() {
    let span1 = Span::new(0, 5);
    let span2 = Span::new(10, 15);
    let merged = span1.merge(span2);
    assert_eq!(merged.start(), 0);
    assert_eq!(merged.end(), 15);
}

#[test]
fn test_span_dummy() {
    let dummy = Span::dummy();
    assert!(dummy.is_synthetic());
    assert!(dummy.is_empty());
}

// ============================================================================
