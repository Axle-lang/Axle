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
// Span Tests
// ============================================================================

#[test]
fn test_span_creation() {
    let span = Span::new(0, 10);
    assert_eq!(span.start, 0);
    assert_eq!(span.end, 10);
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
    assert_eq!(merged.start, 0);
    assert_eq!(merged.end, 10);
}

#[test]
fn test_span_merge_overlapping() {
    let span1 = Span::new(0, 10);
    let span2 = Span::new(5, 15);
    let merged = span1.merge(span2);
    assert_eq!(merged.start, 0);
    assert_eq!(merged.end, 15);
}

#[test]
fn test_span_merge_non_adjacent() {
    let span1 = Span::new(0, 5);
    let span2 = Span::new(10, 15);
    let merged = span1.merge(span2);
    assert_eq!(merged.start, 0);
    assert_eq!(merged.end, 15);
}

#[test]
fn test_span_dummy() {
    let dummy = Span::dummy();
    assert!(dummy.is_synthetic());
    assert!(dummy.is_empty());
}

// ============================================================================
// AxleType Tests
// ============================================================================

#[test]
fn test_type_void() {
    let ty = AxleType::Void;
    assert!(ty.is_void());
    assert!(!ty.is_integer());
}

#[test]
fn test_type_i32() {
    let ty = AxleType::I32;
    assert!(ty.is_integer());
    assert!(!ty.is_void());
}

#[test]
fn test_type_bool() {
    let ty = AxleType::Boolean;
    assert!(!ty.is_void());
    assert!(!ty.is_integer());
}

#[test]
fn test_type_pointer() {
    let inner = Box::new(AxleType::I32);
    let ty = AxleType::Pointer(inner);
    assert!(matches!(ty, AxleType::Pointer(_)));
}

#[test]
fn test_type_array() {
    let element_type = Box::new(AxleType::String);
    let ty = AxleType::Array {
        element_type,
        size: Some(10),
    };
    assert!(matches!(ty, AxleType::Array { .. }));
}

#[test]
fn test_type_nullable() {
    let inner = Box::new(AxleType::String);
    let ty = AxleType::Nullable(inner);
    assert!(matches!(ty, AxleType::Nullable(inner) if matches!(inner.as_ref(), AxleType::String)));
}

#[test]
fn test_type_tuple() {
    let ty = AxleType::Tuple(vec![AxleType::I32, AxleType::Boolean]);
    assert!(matches!(ty, AxleType::Tuple(ref v) if v.len() == 2));
}

#[test]
fn test_type_named() {
    let ty = AxleType::Named {
        name: "MyType".to_string(),
        generic_args: vec![],
    };
    assert!(matches!(ty, AxleType::Named { .. }));
}

#[test]
fn test_type_future() {
    let inner = Box::new(AxleType::I32);
    let ty = AxleType::Future(inner);
    assert!(ty.is_future());
}

#[test]
fn test_type_function() {
    let ty = AxleType::Function {
        params: vec![AxleType::I32, AxleType::Boolean],
        return_type: Box::new(AxleType::String),
        is_async: false,
        is_variadic: false,
    };
    assert!(matches!(ty, AxleType::Function { .. }));
}

#[test]
fn test_type_inferred() {
    let ty = AxleType::Inferred;
    assert!(matches!(ty, AxleType::Inferred));
}

// ============================================================================
// Expression Tests
// ============================================================================

#[test]
fn test_expr_int_literal() {
    let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
    assert_eq!(expr.resolved_type, None);
}

#[test]
fn test_expr_float_literal() {
    let expr = Expression::new(ExpressionKind::FloatLiteral(3.14), Span::new(0, 4), NodeId::new(0));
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
    let expr = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::BoolLiteral(true)));
}

#[test]
fn test_expr_null_literal() {
    let expr = Expression::new(ExpressionKind::NullLiteral, Span::new(0, 4), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::NullLiteral));
}

#[test]
fn test_expr_identifier() {
    let expr = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::Identifier(ref s) if s == "x"));
}

#[test]
fn test_expr_binary_add() {
    let left = Expression::new(ExpressionKind::IntLiteral(1), Span::new(0, 1), NodeId::new(0));
    let right = Expression::new(ExpressionKind::IntLiteral(2), Span::new(4, 5), NodeId::new(0));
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
    let operand = Expression::new(ExpressionKind::IntLiteral(5), Span::new(1, 2), NodeId::new(0));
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
fn test_expr_this() {
    let expr = Expression::new(ExpressionKind::This, Span::new(0, 4), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::This));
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
    let index = Expression::new(ExpressionKind::IntLiteral(0), Span::new(4, 5), NodeId::new(0));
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
    let arg = Expression::new(ExpressionKind::IntLiteral(42), Span::new(4, 6), NodeId::new(0));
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
    let count = Expression::new(ExpressionKind::IntLiteral(10), Span::new(8, 10), NodeId::new(0));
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
    let expr = Expression::new(ExpressionKind::Spawn(Box::new(inner)), Span::new(0, 9), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::Spawn(_)));
}

#[test]
fn test_expr_async_block() {
    let block = Block::empty(Span::new(0, 2));
    let expr = Expression::new(ExpressionKind::AsyncBlock(block), Span::new(0, 2), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::AsyncBlock(_)));
}

#[test]
fn test_expr_struct_init() {
    let field = FieldInit {
        name: "x".to_string(),
        value: Expression::new(ExpressionKind::IntLiteral(42), Span::new(12, 14), NodeId::new(0)),
        span: Span::new(8, 14),
    };
    let expr = Expression::new(
        ExpressionKind::StructInit {
            name: "Point".to_string(),
            fields: vec![field],
        },
        Span::new(0, 16),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::StructInit { .. }));
}

#[test]
fn test_expr_array_init() {
    let elem1 = Expression::new(ExpressionKind::IntLiteral(1), Span::new(1, 2), NodeId::new(0));
    let elem2 = Expression::new(ExpressionKind::IntLiteral(2), Span::new(4, 5), NodeId::new(0));
    let expr = Expression::new(
        ExpressionKind::ArrayInit(vec![elem1, elem2]),
        Span::new(0, 6),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
}

#[test]
fn test_expr_tuple_init() {
    let elem1 = Expression::new(ExpressionKind::IntLiteral(1), Span::new(1, 2), NodeId::new(0));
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
    let operand = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(1, 2), NodeId::new(0));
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
    let expr_inner = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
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
    let expr_inner = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0));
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
    let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4), NodeId::new(0));
    let then_expr = Expression::new(ExpressionKind::IntLiteral(1), Span::new(7, 8), NodeId::new(0));
    let else_expr = Expression::new(ExpressionKind::IntLiteral(2), Span::new(11, 12), NodeId::new(0));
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
    let target = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0));
    let value = Expression::new(ExpressionKind::IntLiteral(42), Span::new(4, 6), NodeId::new(0));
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
    let target = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1), NodeId::new(0));
    let value = Expression::new(ExpressionKind::IntLiteral(5), Span::new(5, 6), NodeId::new(0));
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
    let operand = Expression::new(ExpressionKind::Identifier("i".to_string()), Span::new(0, 1), NodeId::new(0));
    let expr = Expression::new(
        ExpressionKind::PostIncrement(Box::new(operand)),
        Span::new(0, 3),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::PostIncrement(_)));
}

#[test]
fn test_expr_pre_increment() {
    let operand = Expression::new(ExpressionKind::Identifier("i".to_string()), Span::new(2, 3), NodeId::new(0));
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
        ExpressionKind::Await {
            future: Box::new(future),
            timeout: None,
        },
        Span::new(0, 8),
        NodeId::new(0),
    );
    assert!(matches!(expr.kind, ExpressionKind::Await { .. }));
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
    let expr = Expression::new(ExpressionKind::Match { value, arms }, Span::new(0, 10), NodeId::new(0));
    assert!(matches!(expr.kind, ExpressionKind::Match { .. }));
}

#[test]
fn test_expr_resolved_type_none() {
    let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
    assert!(expr.resolved_type.is_none());
}

#[test]
fn test_expr_resolved_type_set() {
    let mut expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
    expr.resolved_type = Some(AxleType::I32);
    assert_eq!(expr.resolved_type, Some(AxleType::I32));
}

// ============================================================================
// Statement Tests
// ============================================================================

#[test]
fn test_statement_variable_decl() {
    let decl = VariableDecl {
        name: "x".to_string(),
        var_type: Some(AxleType::I32),
        initializer: None,
        mutability: Mutability::Mutable,
        is_shared: false,
        is_atomic: false,
        is_volatile: false,
        span: Span::dummy(),
    };
    let stmt = Statement::new(StatementKind::VariableDecl(decl), Span::new(0, 5), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::VariableDecl(_)));
}

#[test]
fn test_statement_expression() {
    let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
    let stmt = Statement::new(StatementKind::Expression(expr), Span::new(0, 2), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Expression(_)));
}

#[test]
fn test_statement_return_some() {
    let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(7, 9), NodeId::new(0));
    let stmt = Statement::new(StatementKind::Return(Some(expr)), Span::new(0, 9), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Return(Some(_))));
}

#[test]
fn test_statement_return_none() {
    let stmt = Statement::new(StatementKind::Return(None), Span::new(0, 6), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Return(None)));
}

#[test]
fn test_statement_break() {
    let stmt = Statement::new(StatementKind::Break, Span::new(0, 5), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Break));
}

#[test]
fn test_statement_continue() {
    let stmt = Statement::new(StatementKind::Continue, Span::new(0, 8), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Continue));
}

#[test]
fn test_statement_block() {
    let block = Block::empty(Span::new(0, 2));
    let stmt = Statement::new(StatementKind::Block(Box::new(block)), Span::new(0, 2), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Block(_)));
}

#[test]
fn test_statement_if_then() {
    let condition = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(3, 7), NodeId::new(0));
    let then_block = Block::empty(Span::new(9, 11));
    let stmt = Statement::new(
        StatementKind::If {
            condition,
            then_block,
            else_block: None,
            else_if: None,
        },
        Span::new(0, 11),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::If { .. }));
}

#[test]
fn test_statement_if_then_else() {
    let condition = Expression::new(ExpressionKind::BoolLiteral(false), Span::new(3, 8), NodeId::new(0));
    let then_block = Block::empty(Span::new(10, 12));
    let else_block = Block::empty(Span::new(18, 20));
    let stmt = Statement::new(
        StatementKind::If {
            condition,
            then_block,
            else_block: Some(else_block),
            else_if: None,
        },
        Span::new(0, 20),
        NodeId::new(0),
    );
    assert!(matches!(
        stmt.kind,
        StatementKind::If {
            else_block: Some(_),
            ..
        }
    ));
}

#[test]
fn test_statement_while() {
    let condition = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(7, 11), NodeId::new(0));
    let body = Block::empty(Span::new(13, 15));
    let stmt = Statement::new(StatementKind::While { condition, body }, Span::new(0, 15), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::While { .. }));
}

#[test]
fn test_statement_do_while() {
    let body = Block::empty(Span::new(3, 5));
    let condition = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(13, 17), NodeId::new(0));
    let stmt = Statement::new(StatementKind::DoWhile { body, condition }, Span::new(0, 17), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::DoWhile { .. }));
}

#[test]
fn test_statement_for_loop() {
    let init = Some(Box::new(Statement::new(
        StatementKind::Break,
        Span::new(4, 9),
        NodeId::new(0),
    )));
    let condition = Some(Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(11, 15),
        NodeId::new(0),
    ));
    let update = Some(Expression::new(
        ExpressionKind::IntLiteral(1),
        Span::new(17, 18),
        NodeId::new(0),
    ));
    let body = Block::empty(Span::new(20, 22));
    let stmt = Statement::new(
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        },
        Span::new(0, 22),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::ForLoop { .. }));
}

#[test]
fn test_statement_for_of() {
    let iterable = Expression::new(
        ExpressionKind::Identifier("items".to_string()),
        Span::new(13, 18),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(20, 22));
    let stmt = Statement::new(
        StatementKind::ForOf {
            pattern: ForPattern::Identifier("item".to_string()),
            iterable,
            body,
        },
        Span::new(0, 22),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
}

#[test]
fn test_statement_for_in() {
    let iterable = Expression::new(
        ExpressionKind::Identifier("items".to_string()),
        Span::new(12, 17),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(19, 21));
    let stmt = Statement::new(
        StatementKind::ForIn {
            pattern: ForPattern::Identifier("i".to_string()),
            iterable,
            body,
        },
        Span::new(0, 21),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::ForIn { .. }));
}

#[test]
fn test_statement_for_of_destructure() {
    let iterable = Expression::new(
        ExpressionKind::Identifier("entries".to_string()),
        Span::new(20, 27),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(29, 31));
    let stmt = Statement::new(
        StatementKind::ForOf {
            pattern: ForPattern::Destructure(vec!["key".to_string(), "value".to_string()]),
            iterable,
            body,
        },
        Span::new(0, 31),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
}

#[test]
fn test_statement_switch() {
    let value = Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(8, 9), NodeId::new(0));
    let stmt = Statement::new(
        StatementKind::Switch {
            value,
            cases: vec![],
            default: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::Switch { .. }));
}

#[test]
fn test_statement_defer() {
    let inner = Statement::new(StatementKind::Break, Span::new(6, 11), NodeId::new(0));
    let stmt = Statement::new(StatementKind::Defer(Box::new(inner)), Span::new(0, 11), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Defer(_)));
}

#[test]
fn test_statement_throw() {
    let expr = Expression::new(
        ExpressionKind::Identifier("exception".to_string()),
        Span::new(6, 15),
        NodeId::new(0),
    );
    let stmt = Statement::new(StatementKind::Throw(expr), Span::new(0, 15), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Throw(_)));
}

#[test]
fn test_statement_free() {
    let expr = Expression::new(
        ExpressionKind::Identifier("ptr".to_string()),
        Span::new(5, 8),
        NodeId::new(0),
    );
    let stmt = Statement::new(StatementKind::Free(expr), Span::new(0, 9), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Free(_)));
}

#[test]
fn test_statement_unset() {
    let stmt = Statement::new(StatementKind::Unset("x".to_string()), Span::new(0, 9), NodeId::new(0));
    assert!(matches!(stmt.kind, StatementKind::Unset(_)));
}

#[test]
fn test_statement_super_call() {
    let arg = Expression::new(ExpressionKind::IntLiteral(42), Span::new(6, 8), NodeId::new(0));
    let stmt = Statement::new(
        StatementKind::SuperCall { args: vec![arg] },
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::SuperCall { .. }));
}

#[test]
fn test_statement_try_catch() {
    let try_block = Block::empty(Span::new(4, 6));
    let catch_clause = CatchClause {
        exception_type: AxleType::Named {
            name: "Exception".to_string(),
            generic_args: vec![],
        },
        variable_name: "e".to_string(),
        body: Block::empty(Span::new(28, 30)),
        span: Span::new(8, 30),
    };
    let stmt = Statement::new(
        StatementKind::TryCatch {
            try_block,
            catches: vec![catch_clause],
        },
        Span::new(0, 30),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::TryCatch { .. }));
}

#[test]
fn test_statement_try_resources() {
    let resource = ResourceDecl {
        name: "reader".to_string(),
        resource_type: AxleType::Named {
            name: "Reader".to_string(),
            generic_args: vec![],
        },
        initializer: Expression::new(
            ExpressionKind::Identifier("open_file".to_string()),
            Span::new(20, 30),
        NodeId::new(0),
        ),
        span: Span::new(5, 30),
    };
    let body = Block::empty(Span::new(32, 34));
    let stmt = Statement::new(
        StatementKind::TryResources {
            resources: vec![resource],
            body,
        },
        Span::new(0, 34),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::TryResources { .. }));
}

#[test]
fn test_statement_synchronized_with_lock() {
    let lock = Expression::new(
        ExpressionKind::Identifier("mutex".to_string()),
        Span::new(13, 18),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(20, 22));
    let stmt = Statement::new(
        StatementKind::Synchronized {
            lock: Some(Box::new(lock)),
            body,
        },
        Span::new(0, 22),
        NodeId::new(0),
    );
    assert!(matches!(
        stmt.kind,
        StatementKind::Synchronized { lock: Some(_), .. }
    ));
}

#[test]
fn test_statement_synchronized_no_lock() {
    let body = Block::empty(Span::new(13, 15));
    let stmt = Statement::new(
        StatementKind::Synchronized { lock: None, body },
        Span::new(0, 15),
        NodeId::new(0),
    );
    assert!(matches!(
        stmt.kind,
        StatementKind::Synchronized { lock: None, .. }
    ));
}

// ============================================================================
// Declaration Tests
// ============================================================================

#[test]
fn test_decl_function_simple() {
    let func = FunctionDecl {
        name: "hello".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        body: Block::empty(Span::new(0, 2)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
            is_native: false,
        generic_params: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Function(func),
        Span::new(0, 10),
        NodeId::new(1),
    );
    assert_eq!(decl.id, NodeId::new(1));
    assert!(!decl.is_export);
}

#[test]
fn test_decl_function_with_params() {
    let params = vec![
        Parameter {
            name: "x".to_string(),
            param_type: AxleType::I32,
            ownership: OwnershipKind::Borrowed,
            span: Span::new(0, 0),
        },
        Parameter {
            name: "y".to_string(),
            param_type: AxleType::I32,
            ownership: OwnershipKind::Borrowed,
            span: Span::new(0, 0),
        },
    ];
    let func = FunctionDecl {
        name: "add".to_string(),
        params,
        return_type: AxleType::I32,
        body: Block::empty(Span::new(0, 2)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
            is_native: false,
        generic_params: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Function(func),
        Span::new(0, 20),
        NodeId::new(2),
    );
    assert!(matches!(decl.kind, DeclarationKind::Function(ref f) if f.params.len() == 2));
}

#[test]
fn test_decl_variable() {
    let var = VariableDecl {
        name: "count".to_string(),
        var_type: Some(AxleType::I32),
        initializer: Some(Expression::new(
            ExpressionKind::IntLiteral(0),
            Span::new(15, 16),
        NodeId::new(0),
        )),
        mutability: Mutability::Mutable,
        is_shared: false,
        is_atomic: false,
        is_volatile: false,
        span: Span::dummy(),
    };
    let decl = Declaration::new(
        DeclarationKind::Variable(var),
        Span::new(0, 16),
        NodeId::new(3),
    );
    assert!(matches!(decl.kind, DeclarationKind::Variable(_)));
}

#[test]
fn test_decl_struct_simple() {
    let struct_decl = StructDecl {
        name: "Point".to_string(),
        fields: vec![],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Struct(struct_decl),
        Span::new(0, 15),
        NodeId::new(4),
    );
    assert!(matches!(decl.kind, DeclarationKind::Struct(ref s) if s.name == "Point"));
}

#[test]
fn test_decl_struct_with_fields() {
    let field1 = StructField {
        name: "x".to_string(),
        field_type: AxleType::I32,
        annotations: vec![],
        visibility: Visibility::Private,
        is_shared: false,
        mutability: Mutability::Mutable,
        is_volatile: false,
        span: Span::new(18, 19),
    };
    let field2 = StructField {
        name: "y".to_string(),
        field_type: AxleType::I32,
        annotations: vec![],
        visibility: Visibility::Private,
        is_shared: false,
        mutability: Mutability::Mutable,
        is_volatile: false,
        span: Span::new(24, 25),
    };
    let struct_decl = StructDecl {
        name: "Point2D".to_string(),
        fields: vec![field1, field2],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Struct(struct_decl),
        Span::new(0, 27),
        NodeId::new(5),
    );
    assert!(matches!(decl.kind, DeclarationKind::Struct(ref s) if s.fields.len() == 2));
}

#[test]
fn test_decl_class_simple() {
    let class = ClassDecl {
        is_abstract: false,
            name: "Animal".to_string(),
        base_class: None,
        interfaces: vec![],
        members: vec![],
        generic_params: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Class(class),
        Span::new(0, 15),
        NodeId::new(6),
    );
    assert!(matches!(decl.kind, DeclarationKind::Class(ref c) if c.name == "Animal"));
}

#[test]
fn test_decl_class_with_base() {
    let class = ClassDecl {
        is_abstract: false,
            name: "Dog".to_string(),
        base_class: Some(AxleType::Named { name: "Animal".to_string(), generic_args: vec![] }),
        interfaces: vec![],
        members: vec![],
        generic_params: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Class(class),
        Span::new(0, 20),
        NodeId::new(7),
    );
    assert!(matches!(
        decl.kind,
        DeclarationKind::Class(ref c) if c.base_class.is_some()
    ));
}

#[test]
fn test_decl_interface() {
    let interface = InterfaceDecl {
        name: "Drawable".to_string(),
        methods: vec![],
        generic_params: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Interface(interface),
        Span::new(0, 20),
        NodeId::new(8),
    );
    assert!(matches!(decl.kind, DeclarationKind::Interface(_)));
}

#[test]
fn test_decl_enum() {
    let var_a = EnumVariant {
        name: "A".to_string(),
        fields: vec![],
        span: Span::new(0, 0),
    };
    let var_b = EnumVariant {
        name: "B".to_string(),
        fields: vec![AxleType::I32],
        span: Span::new(0, 0),
    };
    let enm = EnumDecl {
        name: "Result".to_string(),
        variants: vec![var_a, var_b],
    };
    let decl = Declaration::new(DeclarationKind::Enum(enm), Span::new(0, 20), NodeId::new(9));
    assert!(matches!(
        decl.kind,
        DeclarationKind::Enum(ref e) if e.variants.len() == 2
    ));
}

#[test]
fn test_decl_type_alias() {
    let alias = TypeAliasDecl {
        name: "StringList".to_string(),
        target: AxleType::Array {
            element_type: Box::new(AxleType::String),
            size: None,
        },
    };
    let decl = Declaration::new(
        DeclarationKind::TypeAlias(alias),
        Span::new(0, 25),
        NodeId::new(10),
    );
    assert!(matches!(decl.kind, DeclarationKind::TypeAlias(_)));
}

#[test]
fn test_decl_import() {
    let import = ImportDecl {
        items: vec![ImportItem {
            name: "sqrt".to_string(),
            alias: None,
            span: Span::new(0, 4),
        }],
        source: "math".to_string(),
    };
    let decl = Declaration::new(
        DeclarationKind::Import(import),
        Span::new(0, 25),
        NodeId::new(11),
    );
    assert!(matches!(decl.kind, DeclarationKind::Import(_)));
}

#[test]
fn test_generic_param_simple() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec![],
        span: Span::new(0, 1),
    };
    assert_eq!(param.name, "T");
}

#[test]
fn test_generic_param_with_constraints() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec!["Serializable".to_string(), "Cloneable".to_string()],
        span: Span::new(0, 1),
    };
    assert_eq!(param.constraints.len(), 2);
}

#[test]
fn test_constructor_decl() {
    let ctor = ConstructorDecl {
        params: vec![],
        body: Block::empty(Span::new(0, 2)),
        super_args: None,
    };
    assert!(ctor.super_args.is_none());
}

#[test]
fn test_constructor_with_super() {
    let super_arg = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
    let ctor = ConstructorDecl {
        params: vec![],
        body: Block::empty(Span::new(0, 2)),
        super_args: Some(vec![super_arg]),
    };
    assert!(ctor.super_args.is_some());
}

#[test]
fn test_program_creation() {
    let decl = Declaration::new(
        DeclarationKind::Variable(VariableDecl {
            name: "x".to_string(),
            var_type: Some(AxleType::I32),
            initializer: None,
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: Span::dummy(),
        }),
        Span::new(0, 5),
        NodeId::new(1),
    );
    let program = Program::new(vec![decl], Span::new(0, 5));
    assert_eq!(program.declarations.len(), 1);
}

// ============================================================================
// Visitor Pattern Tests
// ============================================================================

#[test]
fn test_pattern_binding() {
    let pattern = Pattern::Binding("x".to_string());
    assert!(matches!(pattern, Pattern::Binding(_)));
}

#[test]
fn test_pattern_variant() {
    let pattern = Pattern::Variant {
        name: "Some".to_string(),
        bindings: vec!["value".to_string()],
    };
    assert!(matches!(pattern, Pattern::Variant { .. }));
}

#[test]
fn test_for_pattern_identifier() {
    let pattern = ForPattern::Identifier("item".to_string());
    assert!(matches!(pattern, ForPattern::Identifier(ref s) if s == "item"));
}

#[test]
fn test_for_pattern_destructure() {
    let pattern = ForPattern::Destructure(vec!["x".to_string(), "y".to_string()]);
    assert!(matches!(pattern, ForPattern::Destructure(ref v) if v.len() == 2));
}

#[test]
fn test_visitor_walk_pattern() {
    struct TestVisitor {
        visited: bool,
    }

    impl AstVisitor for TestVisitor {
        fn visit_program(&mut self, _: &Program) {}
        fn visit_declaration(&mut self, _: &Declaration) {}
        fn visit_function(&mut self, _: &FunctionDecl) {}
        fn visit_class(&mut self, _: &ClassDecl) {}
        fn visit_struct(&mut self, _: &StructDecl) {}
        fn visit_interface(&mut self, _: &InterfaceDecl) {}
        fn visit_statement(&mut self, _: &Statement) {}
        fn visit_expression(&mut self, _: &Expression) {}
        fn visit_type(&mut self, _: &AxleType) {}
        fn visit_block(&mut self, _: &Block) {}
        fn visit_pattern(&mut self, _pattern: &Pattern) {
            self.visited = true;
        }
    }

    let pattern = Pattern::Binding("test".to_string());
    let mut visitor = TestVisitor { visited: false };
    walk_pattern(&mut visitor, &pattern);
    assert!(visitor.visited);
}
