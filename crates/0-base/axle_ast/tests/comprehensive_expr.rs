#![allow(clippy::approx_constant)]
use axle_ast::*;

// ============================================================================
// Expression Tests
// ============================================================================

#[test]
fn test_expr_int_literal() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
    assert_eq!(expr.resolved_type, None);
}

#[test]
fn test_expr_float_literal() {
    let expr = Expression::new(
        ExpressionKind::FloatLiteral(3.14),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::FloatLiteral(_)));
}

#[test]
fn test_expr_string_literal() {
    let expr = Expression::new(
        ExpressionKind::StringLiteral("hello".to_string()),
        Span::new(0, 7),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::StringLiteral(_)));
}

#[test]
fn test_expr_bool_literal() {
    let expr = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::BoolLiteral(true)));
}

#[test]
fn test_expr_null_literal() {
    let expr = Expression::new(ExpressionKind::NullLiteral, Span::new(0, 4), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::NullLiteral));
}

#[test]
fn test_expr_identifier() {
    let expr = Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(0, 1),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Identifier(ref s) if s == "x"));
}

#[test]
fn test_expr_binary_add() {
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
fn test_expr_unary_negate() {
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
fn test_expr_self() {
    let expr = Expression::new(ExpressionKind::SelfExpr, Span::new(0, 4), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::SelfExpr));
}

#[test]
fn test_expr_field_access() {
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
fn test_expr_safe_field_access() {
    let object = Expression::new(
        ExpressionKind::Identifier("obj".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::SafeFieldAccess {
            object: Box::new(object),
            field: "x".to_string(),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::SafeFieldAccess { .. }));
}

#[test]
fn test_expr_index_access() {
    let object = Expression::new(
        ExpressionKind::Identifier("arr".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let index = Expression::new(
        ExpressionKind::IntLiteral(0),
        Span::new(4, 5),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::IndexAccess {
            object: Box::new(object),
            index: Box::new(index),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::IndexAccess { .. }));
}

#[test]
fn test_expr_function_call() {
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
fn test_expr_method_call() {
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
fn test_expr_new() {
    let expr = Expression::new(
        ExpressionKind::New {
            class_name: "MyClass".to_string(),
            args: vec![],
            generic_args: vec![],
        },
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::New { .. }));
}

#[test]
fn test_expr_malloc() {
    let count = Expression::new(
        ExpressionKind::IntLiteral(10),
        Span::new(8, 10),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Malloc {
            target_type: AxleType::I32,
            count: Box::new(count),
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Malloc { .. }));
}

#[test]
fn test_expr_spawn() {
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

#[test]
fn test_expr_async_block() {
    let block = Block::empty(Span::new(0, 2));
    let expr = Expression::new(
        ExpressionKind::AsyncBlock(block),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::AsyncBlock(_)));
}

#[test]
fn test_expr_struct_init() {
    let field = FieldInit {
        name: "x".to_string(),
        value: Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(12, 14),
            NodeId::new(0),
        ),
        span: Span::new(8, 14),
        shorthand: false,
    };
    let expr = Expression::new(
        ExpressionKind::StructInit {
            spread: None,
            name: "Point".to_string(),
            name_span: Span::new(0, 5),
            fields: vec![field],
        },
        Span::new(0, 16),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::StructInit { .. }));
}

#[test]
fn test_expr_array_init() {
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
fn test_expr_tuple_init() {
    let elem1 = Expression::new(
        ExpressionKind::IntLiteral(1),
        Span::new(1, 2),
        NodeId::new(0),
    );
    let elem2 = Expression::new(
        ExpressionKind::StringLiteral("hello".to_string()),
        Span::new(4, 11),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::TupleInit(vec![elem1, elem2]),
        Span::new(0, 12),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::TupleInit(_)));
}

#[test]
fn test_expr_address_of() {
    let operand = Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(1, 2),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::AddressOf(Box::new(operand)),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::AddressOf(_)));
}

#[test]
fn test_expr_dereference() {
    let operand = Expression::new(
        ExpressionKind::Identifier("ptr".to_string()),
        Span::new(1, 4),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Dereference(Box::new(operand)),
        Span::new(0, 4),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Dereference(_)));
}

#[test]
fn test_expr_cast() {
    let expr_inner = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Cast {
            expr: Box::new(expr_inner),
            target_type: AxleType::I64,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Cast { .. }));
}

#[test]
fn test_expr_type_check() {
    let expr_inner = Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::TypeCheck {
            expr: Box::new(expr_inner),
            check_type: AxleType::I32,
        },
        Span::new(0, 8),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::TypeCheck { .. }));
}

#[test]
fn test_expr_ternary() {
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
fn test_expr_lambda_simple() {
    let param = LambdaParam {
        name: "x".to_string(),
        param_type: Some(AxleType::I32),
    };
    let body = LambdaBody::Expression(Box::new(Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(10, 11),
        NodeId::new(0),
    )));
    let expr = Expression::new(
        ExpressionKind::Lambda {
            params: vec![param],
            body,
            is_async: false,
        },
        Span::new(0, 11),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Lambda { .. }));
}

#[test]
fn test_expr_assignment() {
    let target = Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let value = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(4, 6),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Assignment {
            target: Box::new(target),
            value: Box::new(value),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Assignment { .. }));
}

#[test]
fn test_expr_compound_assignment() {
    let target = Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let value = Expression::new(
        ExpressionKind::IntLiteral(5),
        Span::new(5, 6),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::CompoundAssignment {
            target: Box::new(target),
            op: BinaryOp::Add,
            value: Box::new(value),
        },
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(matches!(
        expr.kind,
        ExpressionKind::CompoundAssignment { .. }
    ));
}

#[test]
fn test_expr_post_increment() {
    let operand = Expression::new(
        ExpressionKind::Identifier("i".to_string()),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::PostIncrement(Box::new(operand)),
        Span::new(0, 3),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::PostIncrement(_)));
}

#[test]
fn test_expr_pre_increment() {
    let operand = Expression::new(
        ExpressionKind::Identifier("i".to_string()),
        Span::new(2, 3),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::PreIncrement(Box::new(operand)),
        Span::new(0, 3),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::PreIncrement(_)));
}

#[test]
fn test_expr_await() {
    let future = Expression::new(
        ExpressionKind::Identifier("fut".to_string()),
        Span::new(0, 3),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::Await(Box::new(future)),
        Span::new(0, 8),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Await(_)));
}

#[test]
fn test_expr_scoped_path() {
    let namespace = Expression::new(
        ExpressionKind::Identifier("Color".to_string()),
        Span::new(0, 5),
        NodeId::new(0),
    );
    let expr = Expression::new(
        ExpressionKind::ScopedPath {
            namespace: Box::new(namespace),
            name: "list".to_string(),
            generic_args: Vec::new(),
        },
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::ScopedPath { .. }));
}

#[test]
fn test_expr_match() {
    let value = Box::new(Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(0, 1),
        NodeId::new(0),
    ));
    let arms = vec![];
    let expr = Expression::new(
        ExpressionKind::Match { value, arms },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Match { .. }));
}

#[test]
fn test_expr_resolved_type_none() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(expr.resolved_type.is_none());
}

#[test]
fn test_expr_resolved_type_set() {
    let mut expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    expr.resolved_type = Some(AxleType::I32);
    assert_eq!(expr.resolved_type, Some(AxleType::I32));
}

// ============================================================================

#[test]
fn test_new_array_carries_its_element_type_and_count() {
    let count = Expression::new(
        ExpressionKind::IntLiteral(8),
        Span::new(8, 9),
        NodeId::new(1),
    );
    let expr = Expression::new(
        ExpressionKind::NewArray {
            element_type: AxleType::I32,
            count: Box::new(count),
        },
        Span::new(0, 10),
        NodeId::new(2),
    );
    let ExpressionKind::NewArray {
        element_type,
        count,
    } = &expr.kind
    else {
        panic!("expected NewArray");
    };
    assert!(matches!(element_type, AxleType::I32));
    assert!(matches!(count.kind, ExpressionKind::IntLiteral(8)));
}
