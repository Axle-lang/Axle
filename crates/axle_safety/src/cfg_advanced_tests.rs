//! Advanced CFG construction tests for complex control flow patterns.

#[cfg(test)]
mod tests {
    use crate::cfg::CfgBuilder;
    use axle_ast::{FunctionDecl, Statement, StatementKind, Block, Expression, ExpressionKind, Span};
    use axle_ast::types::AxleType;

    fn create_function_with_body(statements: Vec<Statement>) -> FunctionDecl {
        FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::new(statements, Span::new(0, 1)),
            throws: vec![],
            is_synchronized: false,
            generic_params: vec![],
        }
    }

    fn create_return_statement() -> Statement {
        Statement::new(
            StatementKind::Return(None),
            Span::new(0, 1),
        )
    }

    fn create_break_statement() -> Statement {
        Statement::new(StatementKind::Break, Span::new(0, 1))
    }

    fn create_continue_statement() -> Statement {
        Statement::new(StatementKind::Continue, Span::new(0, 1))
    }

    // ============ SIMPLE CONTROL FLOW TESTS ============

    #[test]
    fn test_cfg_single_return() {
        let func = create_function_with_body(vec![create_return_statement()]);
        let cfg = CfgBuilder::build_from_function(&func);

        // Should have entry block with return
        let entry = cfg.block(cfg.entry).unwrap();
        assert!(!entry.statements.is_empty());
        assert!(entry.successors.contains(&cfg.exit));
    }

    #[test]
    fn test_cfg_multiple_statements_linear() {
        let func = create_function_with_body(vec![
            create_break_statement(),
            create_continue_statement(),
        ]);
        let cfg = CfgBuilder::build_from_function(&func);

        // Linear flow should have entry → exit
        let entry = cfg.block(cfg.entry).unwrap();
        assert_eq!(entry.statements.len(), 2);
    }

    #[test]
    fn test_cfg_if_without_else() {
        let condition = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let then_block = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition,
                    then_block,
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have entry → then_block and entry → merge_block
        let entry = cfg.block(cfg.entry).unwrap();
        assert!(entry.successors.len() >= 2);
    }

    #[test]
    fn test_cfg_if_with_else() {
        let condition = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let then_block = Block::empty(Span::new(0, 1));
        let else_block = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition,
                    then_block,
                    else_block: Some(else_block),
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have entry → then, entry → else, merge point
        let entry = cfg.block(cfg.entry).unwrap();
        assert!(entry.successors.len() >= 2);
    }

    #[test]
    fn test_cfg_nested_if() {
        let inner_cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let inner_then = Block::empty(Span::new(0, 1));

        let outer_cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let outer_then = Block::new(vec![
            Statement::new(
                StatementKind::If {
                    condition: inner_cond,
                    then_block: inner_then,
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ], Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition: outer_cond,
                    then_block: outer_then,
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have multiple blocks for nested if
        assert!(cfg.blocks.len() >= 3);
    }

    #[test]
    fn test_cfg_while_loop() {
        let condition = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let body = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::While { condition, body },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have condition block with back edge to itself
        let blocks: Vec<_> = cfg.blocks.values().collect();
        let has_back_edge = blocks.iter().any(|b| {
            b.successors.iter().any(|succ| {
                cfg.block(*succ).map(|sb| sb.successors.contains(&b.id)).unwrap_or(false)
            })
        });
        assert!(has_back_edge || blocks.len() > 2); // Back edge or multiple blocks
    }

    #[test]
    fn test_cfg_for_loop() {
        let condition = Some(Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        ));
        let body = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::ForLoop {
                    init: None,
                    condition,
                    update: None,
                    body,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have condition and body blocks
        assert!(cfg.blocks.len() >= 3);
    }

    #[test]
    fn test_cfg_for_each() {
        let iterable = Expression::new(
            ExpressionKind::Identifier("items".to_string()),
            Span::new(0, 1),
        );
        let body = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::ForEach {
                    variable: "item".to_string(),
                    iterable,
                    body,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have iteration, body, and exit blocks
        assert!(cfg.blocks.len() >= 3);
    }

    #[test]
    fn test_cfg_nested_loops() {
        let outer_cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );

        let inner_cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let inner_body = Block::empty(Span::new(0, 1));

        let outer_body = Block::new(vec![
            Statement::new(
                StatementKind::While {
                    condition: inner_cond,
                    body: inner_body,
                },
                Span::new(0, 1),
            ),
        ], Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::While {
                    condition: outer_cond,
                    body: outer_body,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have many blocks for nested loops
        assert!(cfg.blocks.len() >= 5);
    }

    #[test]
    fn test_cfg_if_with_else_if() {
        let cond1 = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let then1 = Block::empty(Span::new(0, 1));

        let cond2 = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let then2 = Block::empty(Span::new(0, 1));

        let else_if_stmt = Box::new(Statement::new(
            StatementKind::If {
                condition: cond2,
                then_block: then2,
                else_block: None,
                else_if: None,
            },
            Span::new(0, 1),
        ));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition: cond1,
                    then_block: then1,
                    else_block: None,
                    else_if: Some(else_if_stmt),
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have blocks for if, else_if, and merge
        assert!(cfg.blocks.len() >= 4);
    }

    #[test]
    fn test_cfg_try_catch() {
        let try_block = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::TryCatch {
                    try_block,
                    catches: vec![],
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have try block and merge block
        assert!(cfg.blocks.len() >= 2);
    }

    #[test]
    fn test_cfg_block_statement() {
        let inner_block = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::Block(Box::new(inner_block)),
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should handle nested blocks
        assert!(cfg.blocks.len() >= 2);
    }

    // ============ COMPLEX CONTROL FLOW TESTS ============

    #[test]
    fn test_cfg_if_loop_combination() {
        let if_cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );

        let loop_cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let loop_body = Block::empty(Span::new(0, 1));

        let if_then = Block::new(vec![
            Statement::new(
                StatementKind::While {
                    condition: loop_cond,
                    body: loop_body,
                },
                Span::new(0, 1),
            ),
        ], Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition: if_cond,
                    then_block: if_then,
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should have blocks for if, loop condition, loop body, merge
        assert!(cfg.blocks.len() >= 5);
    }

    #[test]
    fn test_cfg_early_return_creates_unreachable_block() {
        let func = create_function_with_body(vec![
            create_return_statement(),
            create_break_statement(), // Unreachable
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should still have blocks even with unreachable code
        assert!(cfg.blocks.len() >= 2);
    }

    #[test]
    fn test_cfg_multiple_early_returns() {
        let cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let then_block = Block::new(vec![create_return_statement()], Span::new(0, 1));
        let else_block = Block::new(vec![create_return_statement()], Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition: cond,
                    then_block,
                    else_block: Some(else_block),
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Both paths return → should connect to exit
        let exit = cfg.block(cfg.exit).unwrap();
        assert!(!exit.predecessors.is_empty());
    }

    #[test]
    fn test_cfg_topological_order_contains_all_blocks() {
        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition: Expression::new(
                        ExpressionKind::BoolLiteral(true),
                        Span::new(0, 1),
                    ),
                    then_block: Block::empty(Span::new(0, 1)),
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);
        let topo_order = cfg.topological_order();

        // Should contain both entry and exit
        assert!(topo_order.contains(&cfg.entry));
        assert!(topo_order.contains(&cfg.exit));

        // Should contain all blocks
        for block_id in cfg.blocks.keys() {
            assert!(topo_order.contains(block_id));
        }
    }

    #[test]
    fn test_cfg_reverse_topological_order() {
        let func = create_function_with_body(vec![
            create_return_statement(),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);
        let rev_order = cfg.reverse_topological_order();

        // Should contain both entry and exit
        assert!(rev_order.contains(&cfg.entry));
        assert!(rev_order.contains(&cfg.exit));

        // Should be non-empty
        assert!(!rev_order.is_empty());
    }

    // ============ EDGE CASES ============

    #[test]
    fn test_cfg_empty_function() {
        let func = create_function_with_body(vec![]);
        let cfg = CfgBuilder::build_from_function(&func);

        // Entry should connect to exit
        let entry = cfg.block(cfg.entry).unwrap();
        assert!(entry.successors.contains(&cfg.exit));
    }

    #[test]
    fn test_cfg_very_deep_nesting() {
        let mut body = Block::empty(Span::new(0, 1));

        for _ in 0..5 {
            body = Block::new(vec![
                Statement::new(
                    StatementKind::If {
                        condition: Expression::new(
                            ExpressionKind::BoolLiteral(true),
                            Span::new(0, 1),
                        ),
                        then_block: body,
                        else_block: None,
                        else_if: None,
                    },
                    Span::new(0, 1),
                ),
            ], Span::new(0, 1));
        }

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::Block(Box::new(body)),
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // Should handle deep nesting
        assert!(cfg.blocks.len() > 5);
    }

    #[test]
    fn test_cfg_many_blocks() {
        let mut stmts = vec![];

        for _ in 0..10 {
            stmts.push(Statement::new(
                StatementKind::If {
                    condition: Expression::new(
                        ExpressionKind::BoolLiteral(true),
                        Span::new(0, 1),
                    ),
                    then_block: Block::empty(Span::new(0, 1)),
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ));
        }

        let func = create_function_with_body(stmts);
        let cfg = CfgBuilder::build_from_function(&func);

        // Should have many blocks
        assert!(cfg.blocks.len() > 20);
    }

    #[test]
    fn test_cfg_successors_predecessors_bidirectional() {
        let cond = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(0, 1),
        );
        let then_block = Block::empty(Span::new(0, 1));

        let func = create_function_with_body(vec![
            Statement::new(
                StatementKind::If {
                    condition: cond,
                    then_block,
                    else_block: None,
                    else_if: None,
                },
                Span::new(0, 1),
            ),
        ]);

        let cfg = CfgBuilder::build_from_function(&func);

        // For each edge, both directions should be recorded
        for (&block_id, block) in &cfg.blocks {
            for &succ in &block.successors {
                let succ_block = cfg.block(succ).unwrap();
                assert!(succ_block.predecessors.contains(&block_id));
            }
        }
    }
}
