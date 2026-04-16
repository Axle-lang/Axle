use axle_ast::{Expression, ExpressionKind, NodeId, Span};
use axle_safety::analysis::auto_defer::is_malloc_expression;
use axle_safety::analysis::expr_walker::variable_referenced_in_expr;

#[test]
fn test_var_ref_in_unary_negate() {
    let expr = Expression::new(
        ExpressionKind::Unary {
            op: axle_ast::expression::UnaryOp::Negate,
            operand: Box::new(Expression::new(
                ExpressionKind::Identifier("x".to_string()),
                Span::new(0, 1),
                NodeId::new(0),
            )),
        },
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(!variable_referenced_in_expr(&expr, "y"));
}

#[test]
fn test_var_ref_in_nested_binary_ops() {
    let expr = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(Expression::new(
                ExpressionKind::Binary {
                    left: Box::new(Expression::new(
                        ExpressionKind::Identifier("x".to_string()),
                        Span::new(0, 1),
        NodeId::new(0),
                    )),
                    op: axle_ast::expression::BinaryOp::Add,
                    right: Box::new(Expression::new(
                        ExpressionKind::IntLiteral(1),
                        Span::new(4, 5),
        NodeId::new(0),
                    )),
                },
                Span::new(0, 5),
        NodeId::new(0),
            )),
            op: axle_ast::expression::BinaryOp::Mul,
            right: Box::new(Expression::new(
                ExpressionKind::IntLiteral(2),
                Span::new(8, 9),
        NodeId::new(0),
            )),
        },
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(!variable_referenced_in_expr(&expr, "y"));
}

#[test]
fn test_var_ref_in_field_access() {
    let expr = Expression::new(
        ExpressionKind::FieldAccess {
            object: Box::new(Expression::new(
                ExpressionKind::Identifier("obj".to_string()),
                Span::new(0, 3),
        NodeId::new(0),
            )),
            field: "field".to_string(),
        },
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "obj"));
    assert!(!variable_referenced_in_expr(&expr, "other"));
}

#[test]
fn test_var_ref_in_index_access() {
    let expr = Expression::new(
        ExpressionKind::IndexAccess {
            object: Box::new(Expression::new(
                ExpressionKind::Identifier("arr".to_string()),
                Span::new(0, 3),
        NodeId::new(0),
            )),
            index: Box::new(Expression::new(
                ExpressionKind::IntLiteral(0),
                Span::new(4, 5),
        NodeId::new(0),
            )),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "arr"));
    assert!(!variable_referenced_in_expr(&expr, "i"));
}

#[test]
fn test_var_ref_in_index_with_var() {
    let expr = Expression::new(
        ExpressionKind::IndexAccess {
            object: Box::new(Expression::new(
                ExpressionKind::Identifier("arr".to_string()),
                Span::new(0, 3),
        NodeId::new(0),
            )),
            index: Box::new(Expression::new(
                ExpressionKind::Identifier("i".to_string()),
                Span::new(4, 5),
        NodeId::new(0),
            )),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "arr"));
    assert!(variable_referenced_in_expr(&expr, "i"));
}

#[test]
fn test_var_ref_in_dereference() {
    let expr = Expression::new(
        ExpressionKind::Dereference(Box::new(Expression::new(
            ExpressionKind::Identifier("ptr".to_string()),
            Span::new(0, 3),
        NodeId::new(0),
        ))),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "ptr"));
    assert!(!variable_referenced_in_expr(&expr, "other"));
}

#[test]
fn test_var_ref_in_address_of() {
    let expr = Expression::new(
        ExpressionKind::AddressOf(Box::new(Expression::new(
            ExpressionKind::Identifier("var".to_string()),
            Span::new(0, 3),
        NodeId::new(0),
        ))),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "var"));
    assert!(!variable_referenced_in_expr(&expr, "other"));
}

#[test]
fn test_var_ref_in_ternary() {
    let expr = Expression::new(
        ExpressionKind::Ternary {
            condition: Box::new(Expression::new(
                ExpressionKind::Identifier("cond".to_string()),
                Span::new(0, 4),
        NodeId::new(0),
            )),
            then_expr: Box::new(Expression::new(
                ExpressionKind::Identifier("a".to_string()),
                Span::new(6, 7),
        NodeId::new(0),
            )),
            else_expr: Box::new(Expression::new(
                ExpressionKind::Identifier("b".to_string()),
                Span::new(10, 11),
        NodeId::new(0),
            )),
        },
        Span::new(0, 11),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "cond"));
    assert!(variable_referenced_in_expr(&expr, "a"));
    assert!(variable_referenced_in_expr(&expr, "b"));
    assert!(!variable_referenced_in_expr(&expr, "other"));
}

#[test]
fn test_var_ref_in_array_init_single() {
    let expr = Expression::new(
        ExpressionKind::ArrayInit(vec![Expression::new(
            ExpressionKind::Identifier("x".to_string()),
            Span::new(0, 1),
        NodeId::new(0),
        )]),
        Span::new(0, 3),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(!variable_referenced_in_expr(&expr, "y"));
}

#[test]
fn test_var_ref_in_array_init_multiple() {
    let expr = Expression::new(
        ExpressionKind::ArrayInit(vec![
            Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0)),
            Expression::new(ExpressionKind::Identifier("y".to_string()), Span::new(3, 4), NodeId::new(0)),
            Expression::new(ExpressionKind::Identifier("z".to_string()), Span::new(6, 7), NodeId::new(0)),
        ]),
        Span::new(0, 8),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(variable_referenced_in_expr(&expr, "y"));
    assert!(variable_referenced_in_expr(&expr, "z"));
    assert!(!variable_referenced_in_expr(&expr, "w"));
}

#[test]
fn test_var_ref_in_assignment_target() {
    let expr = Expression::new(
        ExpressionKind::Assignment {
            target: Box::new(Expression::new(
                ExpressionKind::Identifier("x".to_string()),
                Span::new(0, 1),
        NodeId::new(0),
            )),
            value: Box::new(Expression::new(
                ExpressionKind::IntLiteral(42),
                Span::new(4, 6),
        NodeId::new(0),
            )),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(!variable_referenced_in_expr(&expr, "y"));
}

#[test]
fn test_var_ref_in_assignment_value() {
    let expr = Expression::new(
        ExpressionKind::Assignment {
            target: Box::new(Expression::new(
                ExpressionKind::Identifier("x".to_string()),
                Span::new(0, 1),
        NodeId::new(0),
            )),
            value: Box::new(Expression::new(
                ExpressionKind::Identifier("y".to_string()),
                Span::new(4, 5),
        NodeId::new(0),
            )),
        },
        Span::new(0, 5),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(variable_referenced_in_expr(&expr, "y"));
}

#[test]
fn test_var_ref_in_complex_nested_expr() {
    let expr = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(Expression::new(
                ExpressionKind::FieldAccess {
                    object: Box::new(Expression::new(
                        ExpressionKind::Identifier("obj".to_string()),
                        Span::new(0, 3),
        NodeId::new(0),
                    )),
                    field: "field".to_string(),
                },
                Span::new(0, 9),
        NodeId::new(0),
            )),
            op: axle_ast::expression::BinaryOp::Add,
            right: Box::new(Expression::new(
                ExpressionKind::IndexAccess {
                    object: Box::new(Expression::new(
                        ExpressionKind::Identifier("arr".to_string()),
                        Span::new(12, 15),
        NodeId::new(0),
                    )),
                    index: Box::new(Expression::new(
                        ExpressionKind::Identifier("i".to_string()),
                        Span::new(16, 17),
        NodeId::new(0),
                    )),
                },
                Span::new(12, 18),
        NodeId::new(0),
            )),
        },
        Span::new(0, 18),
        NodeId::new(0),
    );
    assert!(variable_referenced_in_expr(&expr, "obj"));
    assert!(variable_referenced_in_expr(&expr, "arr"));
    assert!(variable_referenced_in_expr(&expr, "i"));
    assert!(!variable_referenced_in_expr(&expr, "other"));
}

#[test]
fn test_is_malloc_exact_name() {
    let malloc_call = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(Expression::new(
                ExpressionKind::Identifier("malloc".to_string()),
                Span::new(0, 6),
        NodeId::new(0),
            )),
            args: vec![],
            generic_args: vec![],
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(is_malloc_expression(&malloc_call));
}

#[test]
fn test_is_malloc_with_args() {
    let malloc_call = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(Expression::new(
                ExpressionKind::Identifier("malloc".to_string()),
                Span::new(0, 6),
        NodeId::new(0),
            )),
            args: vec![Expression::new(
                ExpressionKind::IntLiteral(10),
                Span::new(7, 9),
        NodeId::new(0),
            )],
            generic_args: vec![],
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(is_malloc_expression(&malloc_call));
}

#[test]
fn test_is_malloc_with_generic_args() {
    let malloc_call = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(Expression::new(
                ExpressionKind::Identifier("malloc".to_string()),
                Span::new(0, 6),
        NodeId::new(0),
            )),
            args: vec![],
            generic_args: vec![axle_ast::types::AxleType::I32],
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(is_malloc_expression(&malloc_call));
}

#[test]
fn test_is_not_malloc_other_function() {
    let other_call = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(Expression::new(
                ExpressionKind::Identifier("free".to_string()),
                Span::new(0, 4),
        NodeId::new(0),
            )),
            args: vec![],
            generic_args: vec![],
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(!is_malloc_expression(&other_call));
}

#[test]
fn test_is_malloc_nested_in_expression() {
    let expr = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(Expression::new(
                ExpressionKind::FunctionCall {
                    callee: Box::new(Expression::new(
                        ExpressionKind::Identifier("malloc".to_string()),
                        Span::new(0, 6),
        NodeId::new(0),
                    )),
                    args: vec![],
                    generic_args: vec![],
                },
                Span::new(0, 10),
        NodeId::new(0),
            )),
            op: axle_ast::expression::BinaryOp::Add,
            right: Box::new(Expression::new(
                ExpressionKind::IntLiteral(1),
                Span::new(13, 14),
        NodeId::new(0),
            )),
        },
        Span::new(0, 14),
        NodeId::new(0),
    );
    assert!(!is_malloc_expression(&expr));
    if let ExpressionKind::Binary { left, .. } = &expr.kind {
        assert!(is_malloc_expression(left));
    }
}

#[test]
fn test_var_ref_with_empty_string_name() {
    let expr = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0));
    assert!(!variable_referenced_in_expr(&expr, ""));
}

#[test]
fn test_var_ref_case_sensitive() {
    let expr = Expression::new(ExpressionKind::Identifier("X".to_string()), Span::new(0, 1), NodeId::new(0));
    assert!(variable_referenced_in_expr(&expr, "X"));
    assert!(!variable_referenced_in_expr(&expr, "x"));
}

#[test]
fn test_var_ref_in_literal_expressions() {
    let int_lit = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
    let float_lit = Expression::new(ExpressionKind::FloatLiteral(3.14), Span::new(0, 4), NodeId::new(0));
    let string_lit = Expression::new(
        ExpressionKind::StringLiteral("hello".to_string()),
        Span::new(0, 7),
        NodeId::new(0),
    );
    let bool_lit = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4), NodeId::new(0));
    let null_lit = Expression::new(ExpressionKind::NullLiteral, Span::new(0, 4), NodeId::new(0));

    for lit in [&int_lit, &float_lit, &string_lit, &bool_lit, &null_lit] {
        assert!(!variable_referenced_in_expr(lit, "x"));
        assert!(!variable_referenced_in_expr(lit, "anything"));
    }
}

#[test]
fn test_var_ref_deeply_nested_structure() {
    let mut expr = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0));

    for _ in 0..10 {
        expr = Expression::new(
            ExpressionKind::Unary {
                op: axle_ast::expression::UnaryOp::Negate,
                operand: Box::new(expr),
            },
            Span::new(0, 5),
        NodeId::new(0),
        );
    }

    assert!(variable_referenced_in_expr(&expr, "x"));
    assert!(!variable_referenced_in_expr(&expr, "y"));
}
