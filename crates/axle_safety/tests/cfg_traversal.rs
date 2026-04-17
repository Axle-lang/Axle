use axle_ast::types::AxleType;
use axle_ast::{Block, Expression, ExpressionKind, FunctionDecl, NodeId, Span, Statement, StatementKind};
use axle_safety::cfg::CfgBuilder;

fn create_function_with_body(statements: Vec<Statement>) -> FunctionDecl {
    FunctionDecl {
        name: "test".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        body: Block::new(statements, Span::new(0, 1)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
        is_native: false,
        generic_params: vec![],
    }
}

fn create_return_statement() -> Statement {
    Statement::new(StatementKind::Return(None), Span::new(0, 1), NodeId::new(0))
}

fn create_break_statement() -> Statement {
    Statement::new(StatementKind::Break, Span::new(0, 1), NodeId::new(0))
}

fn create_continue_statement() -> Statement {
    Statement::new(StatementKind::Continue, Span::new(0, 1), NodeId::new(0))
}

fn test_cfg_early_return_creates_unreachable_block() {
    let func = create_function_with_body(vec![create_return_statement(), create_break_statement()]);

    let cfg = CfgBuilder::build_from_function(&func);
    assert!(cfg.blocks.len() >= 2);
}

#[test]
fn test_cfg_multiple_early_returns() {
    let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 1), NodeId::new(0));
    let then_block = Block::new(vec![create_return_statement()], Span::new(0, 1));
    let else_block = Block::new(vec![create_return_statement()], Span::new(0, 1));

    let func = create_function_with_body(vec![Statement::new(
        StatementKind::If {
            condition: cond,
            then_block,
            else_block: Some(else_block),
            else_if: None,
        },
        Span::new(0, 1),
        NodeId::new(0),
    )]);

    let cfg = CfgBuilder::build_from_function(&func);
    let exit = cfg.block(cfg.exit).unwrap();
    assert!(!exit.predecessors.is_empty());
}

#[test]
fn test_cfg_topological_order_contains_all_blocks() {
    let func = create_function_with_body(vec![Statement::new(
        StatementKind::If {
            condition: Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 1), NodeId::new(0)),
            then_block: Block::empty(Span::new(0, 1)),
            else_block: None,
            else_if: None,
        },
        Span::new(0, 1),
        NodeId::new(0),
    )]);

    let cfg = CfgBuilder::build_from_function(&func);
    let topo_order = cfg.topological_order();
    assert!(topo_order.contains(&cfg.entry));
    assert!(topo_order.contains(&cfg.exit));

    for block_id in cfg.blocks.keys() {
        assert!(topo_order.contains(block_id));
    }
}

#[test]
fn test_cfg_reverse_topological_order() {
    let func = create_function_with_body(vec![create_return_statement()]);
    let cfg = CfgBuilder::build_from_function(&func);
    let rev_order = cfg.reverse_topological_order();
    assert!(rev_order.contains(&cfg.entry));
    assert!(rev_order.contains(&cfg.exit));
    assert!(!rev_order.is_empty());
}

#[test]
fn test_cfg_empty_function() {
    let func = create_function_with_body(vec![]);
    let cfg = CfgBuilder::build_from_function(&func);
    let entry = cfg.block(cfg.entry).unwrap();
    assert!(entry.successors.contains(&cfg.exit));
}

#[test]
fn test_cfg_very_deep_nesting() {
    let mut body = Block::empty(Span::new(0, 1));

    for _ in 0..5 {
        body = Block::new(
            vec![Statement::new(
                StatementKind::If {
                    condition: Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 1), NodeId::new(0)),
                    then_block: body,
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
        NodeId::new(0),
            )],
            Span::new(0, 1),
        );
    }

    let func = create_function_with_body(vec![Statement::new(
        StatementKind::Block(Box::new(body)),
        Span::new(0, 1),
        NodeId::new(0),
    )]);

    let cfg = CfgBuilder::build_from_function(&func);
    assert!(cfg.blocks.len() > 5);
}

#[test]
fn test_cfg_many_blocks() {
    let mut stmts = vec![];

    for _ in 0..10 {
        stmts.push(Statement::new(
            StatementKind::If {
                condition: Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 1), NodeId::new(0)),
                then_block: Block::empty(Span::new(0, 1)),
                else_block: None,
                else_if: None,
            },
            Span::new(0, 1),
        NodeId::new(0),
        ));
    }

    let func = create_function_with_body(stmts);
    let cfg = CfgBuilder::build_from_function(&func);
    assert!(cfg.blocks.len() > 20);
}

#[test]
fn test_cfg_successors_predecessors_bidirectional() {
    let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 1), NodeId::new(0));
    let then_block = Block::empty(Span::new(0, 1));

    let func = create_function_with_body(vec![Statement::new(
        StatementKind::If {
            condition: cond,
            then_block,
            else_block: None,
            else_if: None,
        },
        Span::new(0, 1),
        NodeId::new(0),
    )]);

    let cfg = CfgBuilder::build_from_function(&func);
    for (&block_id, block) in &cfg.blocks {
        for &succ in &block.successors {
            let succ_block = cfg.block(succ).unwrap();
            assert!(succ_block.predecessors.contains(&block_id));
        }
    }
}
