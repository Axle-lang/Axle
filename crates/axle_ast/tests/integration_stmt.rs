use axle_ast::*;

// ============ STATEMENT VARIANTS ============

#[test]
fn test_statement_variable_decl() {
    let var_decl = VariableDecl {
        name: "x".to_string(),
        var_type: Some(AxleType::I32),
        mutability: Mutability::Mutable,
        initializer: Some(Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        )),
        is_shared: false,
        is_atomic: false,
        is_volatile: false,
        span: Span::dummy(),
    };

    let stmt = Statement::new(
        StatementKind::VariableDecl(var_decl),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(stmt.kind, StatementKind::VariableDecl(_)));
}

#[test]
fn test_statement_if_else() {
    let cond = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(0, 4),
        NodeId::new(0),
    );
    let then_block = Block::empty(Span::new(5, 7));
    let else_block = Block::empty(Span::new(10, 12));

    let if_stmt = Statement::new(
        StatementKind::If {
            condition: cond,
            then_block,
            else_block: Some(else_block),
            else_if: None,
        },
        Span::new(0, 12),
        NodeId::new(0),
    );

    assert!(matches!(if_stmt.kind, StatementKind::If { .. }));
}

#[test]
fn test_statement_for_loop() {
    let init = Statement::new(
        StatementKind::Expression(Expression::new(
            ExpressionKind::IntLiteral(0),
            Span::new(0, 1),
            NodeId::new(0),
        )),
        Span::new(0, 1),
        NodeId::new(0),
    );
    let cond = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(0, 4),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(0, 2));

    let for_stmt = Statement::new(
        StatementKind::ForLoop {
            init: Some(Box::new(init)),
            condition: Some(cond),
            update: None,
            body,
            vectorize_hint: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(for_stmt.kind, StatementKind::ForLoop { .. }));
}

#[test]
fn test_statement_for_of_loop() {
    let iterable = Expression::new(
        ExpressionKind::Identifier("items".to_string()),
        Span::new(0, 5),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(0, 2));

    let for_of_stmt = Statement::new(
        StatementKind::ForOf {
            pattern: ForPattern::Identifier("item".to_string()),
            iterable,
            body,
            vectorize_hint: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(for_of_stmt.kind, StatementKind::ForOf { .. }));
}

#[test]
fn test_statement_for_in_loop() {
    let iterable = Expression::new(
        ExpressionKind::Identifier("items".to_string()),
        Span::new(0, 5),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(0, 2));

    let for_in_stmt = Statement::new(
        StatementKind::ForIn {
            pattern: ForPattern::Identifier("index".to_string()),
            iterable,
            body,
            vectorize_hint: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(for_in_stmt.kind, StatementKind::ForIn { .. }));
}

#[test]
fn test_statement_for_of_destructure() {
    let iterable = Expression::new(
        ExpressionKind::Identifier("entries".to_string()),
        Span::new(0, 7),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(0, 2));

    let for_of_stmt = Statement::new(
        StatementKind::ForOf {
            pattern: ForPattern::Destructure(vec!["key".to_string(), "value".to_string()]),
            iterable,
            body,
            vectorize_hint: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(for_of_stmt.kind, StatementKind::ForOf { .. }));
}

#[test]
fn test_statement_while_loop() {
    let cond = Expression::new(
        ExpressionKind::BoolLiteral(true),
        Span::new(0, 4),
        NodeId::new(0),
    );
    let body = Block::empty(Span::new(0, 2));

    let while_stmt = Statement::new(
        StatementKind::While {
            condition: cond,
            body,
            vectorize_hint: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(while_stmt.kind, StatementKind::While { .. }));
}

#[test]
fn test_statement_return() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    let return_stmt = Statement::new(
        StatementKind::Return(Some(expr)),
        Span::new(0, 8),
        NodeId::new(0),
    );

    assert!(matches!(return_stmt.kind, StatementKind::Return(Some(_))));
}

#[test]
fn test_statement_break_continue() {
    let break_stmt = Statement::new(StatementKind::Break, Span::new(0, 5), NodeId::new(0));
    assert!(matches!(break_stmt.kind, StatementKind::Break));

    let continue_stmt = Statement::new(StatementKind::Continue, Span::new(0, 8), NodeId::new(0));
    assert!(matches!(continue_stmt.kind, StatementKind::Continue));
}

#[test]
fn test_statement_defer() {
    let expr = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(Expression::new(
                ExpressionKind::Identifier("cleanup".to_string()),
                Span::new(0, 7),
                NodeId::new(0),
            )),
            args: vec![],
            generic_args: vec![],
        },
        Span::new(0, 9),
        NodeId::new(0),
    );
    let defer_stmt = Statement::new(
        StatementKind::Defer(Box::new(Statement::new(
            StatementKind::Expression(expr),
            Span::new(0, 9),
            NodeId::new(0),
        ))),
        Span::new(0, 9),
        NodeId::new(0),
    );

    assert!(matches!(defer_stmt.kind, StatementKind::Defer(_)));
}

#[test]
fn test_statement_throw() {
    let expr = Expression::new(
        ExpressionKind::Identifier("error".to_string()),
        Span::new(0, 5),
        NodeId::new(0),
    );
    let throw_stmt = Statement::new(StatementKind::Throw(expr), Span::new(0, 10), NodeId::new(0));

    assert!(matches!(throw_stmt.kind, StatementKind::Throw(_)));
}

#[test]
fn test_statement_try_catch() {
    let try_block = Block::empty(Span::new(0, 2));
    let catch_block = Block::empty(Span::new(5, 7));

    let catch_clause = CatchClause {
        exception_types: vec![AxleType::Named {
            name: "IOException".to_string(),
            generic_args: vec![],
        }],
        variable_name: "e".to_string(),
        body: catch_block,
        span: Span::new(5, 7),
    };

    let try_catch_stmt = Statement::new(
        StatementKind::TryCatch {
            try_block,
            catches: vec![catch_clause],
            finally_block: None,
        },
        Span::new(0, 10),
        NodeId::new(0),
    );

    assert!(matches!(
        try_catch_stmt.kind,
        StatementKind::TryCatch { .. }
    ));
}

#[test]
fn test_statement_block() {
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
    let block = Block::new(vec![stmt], Span::new(0, 4));

    let block_stmt = Statement::new(
        StatementKind::Block(Box::new(block)),
        Span::new(0, 4),
        NodeId::new(0),
    );

    assert!(matches!(block_stmt.kind, StatementKind::Block(_)));
}
