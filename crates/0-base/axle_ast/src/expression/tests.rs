use std::mem;

use super::*;

/// The most an `Expression` may weigh, in bytes.
const EXPRESSION_NODE_BYTES_MAX: usize = 144;

#[test]
fn test_int_literal() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
}

/// An expression node is allocated once per expression of every crate a build
/// parses, so a field added here is paid that many times. The ceiling is the
/// node as it stands; a field that raises it has to be worth the whole tree.
#[test]
fn test_expression_node_stays_within_its_size_ceiling() {
    let size = mem::size_of::<Expression>();
    assert!(
        size <= EXPRESSION_NODE_BYTES_MAX,
        "Expression is {size} bytes"
    );
}

#[test]
fn test_binary_operation() {
    let left = Expression::new(
        ExpressionKind::IntLiteral(1),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let right = Expression::new(
        ExpressionKind::IntLiteral(2),
        Span::new(4, 5),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(left),
            op: BinaryOp::Add,
            right: Box::new(right),
        },
        Span::new(0, 5),
        NodeId::new(0),
    );
    assert!(matches!(
        expr.kind,
        ExpressionKind::Binary {
            op: BinaryOp::Add,
            ..
        }
    ));
}

#[test]
fn test_unary_operation() {
    let operand = Expression::new(
        ExpressionKind::IntLiteral(5),
        Span::new(1, 2),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand: Box::new(operand),
        },
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(
        expr.kind,
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            ..
        }
    ));
}

#[test]
fn test_function_call() {
    let callee = Expression::new(
        ExpressionKind::Identifier("foo".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let arg = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(4, 6),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(callee),
            args: vec![arg],
            generic_args: vec![],
        },
        Span::new(0, 7),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::FunctionCall { .. }));
}

#[test]
fn test_method_call() {
    let object = Expression::new(
        ExpressionKind::Identifier("obj".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::MethodCall {
            object: Box::new(object),
            method: "foo".to_string(),
            method_span: Span::new(4, 7),
            args: vec![],
            generic_args: vec![],
        },
        Span::new(0, 8),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::MethodCall { .. }));
}

#[test]
fn test_field_access() {
    let object = Expression::new(
        ExpressionKind::Identifier("obj".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::FieldAccess {
            object: Box::new(object),
            field: "x".to_string(),
        },
        Span::new(0, 5),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::FieldAccess { .. }));
}

#[test]
fn test_array_init() {
    let elem1 = Expression::new(
        ExpressionKind::IntLiteral(1),
        Span::new(1, 2),
        NodeId::new(0),
    );
    let elem2 = Expression::new(
        ExpressionKind::IntLiteral(2),
        Span::new(4, 5),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::ArrayInit(vec![elem1, elem2]),
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
}

#[test]
fn test_ternary() {
    let cond = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(0, 4),
        NodeId::new(0),
    );
    let then_expr = Expression::new(
        ExpressionKind::IntLiteral(1),
        Span::new(7, 8),
        NodeId::new(0),
    );
    let else_expr = Expression::new(
        ExpressionKind::IntLiteral(2),
        Span::new(11, 12),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Ternary {
            condition: Box::new(cond),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        },
        Span::new(0, 12),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Ternary { .. }));
}

#[test]
fn test_spawn() {
    let inner = Expression::new(
        ExpressionKind::Identifier("foo".to_string()),
        Span::new(6, 9),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Spawn(Box::new(inner)),
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Spawn(_)));
}
