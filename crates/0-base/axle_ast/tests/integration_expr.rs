#![allow(clippy::approx_constant)]
use axle_ast::expression::*;
use axle_ast::{NodeId, Span};

// ============ EXPRESSION VARIANTS ============

#[test]
fn test_expression_literals() {
    let int_lit = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(int_lit.kind, ExpressionKind::IntLiteral(42)));

    let float_lit = Expression::new(
        ExpressionKind::FloatLiteral(3.14),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(matches!(float_lit.kind, ExpressionKind::FloatLiteral(_)));

    let string_lit = Expression::new(
        ExpressionKind::StringLiteral("hello".to_string()),
        Span::new(0, 7),
        NodeId::new(0),
    );
    assert!(matches!(string_lit.kind, ExpressionKind::StringLiteral(_)));

    let bool_lit = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(matches!(bool_lit.kind, ExpressionKind::BoolLiteral(true)));

    let char_lit = Expression::new(
        ExpressionKind::CharLiteral('a'),
        Span::new(0, 3),
        NodeId::new(0),
    );
    assert!(matches!(char_lit.kind, ExpressionKind::CharLiteral('a')));

    let null_lit = Expression::new(ExpressionKind::NullLiteral, Span::new(0, 4), NodeId::new(0));
    assert!(matches!(null_lit.kind, ExpressionKind::NullLiteral));
}

#[test]
fn test_expression_unary_operations() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(5),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let negate = Expression::new(
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand: Box::new(expr),
        },
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(
        negate.kind,
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            ..
        }
    ));
}

#[test]
fn test_expression_ternary() {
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

    let ternary = Expression::new(
        ExpressionKind::Ternary {
            condition: Box::new(cond),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        },
        Span::new(0, 12),
        NodeId::new(0),
    );

    assert!(matches!(ternary.kind, ExpressionKind::Ternary { .. }));
}

#[test]
fn test_expression_function_call() {
    let callee = Expression::new(
        ExpressionKind::Identifier("foo".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let arg1 = Expression::new(
        ExpressionKind::IntLiteral(1),
        Span::new(4, 5),
        NodeId::new(0),
    );
    let arg2 = Expression::new(
        ExpressionKind::IntLiteral(2),
        Span::new(7, 8),
        NodeId::new(0),
    );

    let call = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(callee),
            args: vec![arg1, arg2],
            generic_args: vec![],
        },
        Span::new(0, 9),
        NodeId::new(0),
    );

    assert!(matches!(call.kind, ExpressionKind::FunctionCall { .. }));
}

#[test]
fn test_expression_array_init() {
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

    let array = Expression::new(
        ExpressionKind::ArrayInit(vec![elem1, elem2]),
        Span::new(0, 6),
        NodeId::new(0),
    );

    assert!(matches!(array.kind, ExpressionKind::ArrayInit(_)));
}

#[test]
fn test_expression_struct_init() {
    let field_init = FieldInit {
        name: "x".to_string(),
        value: Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        ),
        span: Span::new(0, 2),
        shorthand: false,
    };

    let struct_init = Expression::new(
        ExpressionKind::StructInit {
            spread: None,
            name: "Point".to_string(),
            name_span: Span::new(0, 5),
            fields: vec![field_init],
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(
        struct_init.kind,
        ExpressionKind::StructInit { .. }
    ));
}
