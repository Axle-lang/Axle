use axle_ast::*;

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
    let stmt = Statement::new(
        StatementKind::VariableDecl(decl),
        Span::new(0, 5),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::VariableDecl(_)));
}

#[test]
fn test_statement_expression() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    let stmt = Statement::new(
        StatementKind::Expression(expr),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::Expression(_)));
}

#[test]
fn test_statement_return_some() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(7, 9),
        NodeId::new(0),
    );
    let stmt = Statement::new(
        StatementKind::Return(Some(expr)),
        Span::new(0, 9),
        NodeId::new(0),
    );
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
    let stmt = Statement::new(
        StatementKind::Block(Box::new(block)),
        Span::new(0, 2),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::Block(_)));
}

#[test]
fn test_statement_if_then() {
    let condition = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(3, 7),
        NodeId::new(0),
    );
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
    let condition = Expression::new(
        ExpressionKind::BoolLiteral(false),
        Span::new(3, 8),
        NodeId::new(0),
    );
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
    let condition = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(7, 11),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(13, 15));
    let stmt = Statement::new(
        StatementKind::While {
            condition,
            body,
            vectorize_hint: None,
        },
        Span::new(0, 15),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::While { .. }));
}

#[test]
fn test_statement_do_while() {
    let body = Block::empty(Span::new(3, 5));
    let condition = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(13, 17),
        NodeId::new(0),
    );
    let stmt = Statement::new(
        StatementKind::DoWhile {
            body,
            condition,
            vectorize_hint: None,
        },
        Span::new(0, 17),
        NodeId::new(0),
    );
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
            vectorize_hint: None,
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
            vectorize_hint: None,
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
            vectorize_hint: None,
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
            vectorize_hint: None,
        },
        Span::new(0, 31),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
}

#[test]
fn test_statement_switch() {
    let value = Expression::new(
        ExpressionKind::Identifier("x".to_string()),
        Span::new(8, 9),
        NodeId::new(0),
    );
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
    let stmt = Statement::new(
        StatementKind::Defer(Box::new(inner)),
        Span::new(0, 11),
        NodeId::new(0),
    );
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
    let stmt = Statement::new(
        StatementKind::Unset("x".to_string()),
        Span::new(0, 9),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::Unset(_)));
}

#[test]
fn test_statement_super_call() {
    let arg = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(6, 8),
        NodeId::new(0),
    );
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
