//! Integration tests for statement parsing.

#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    #[test]
    fn test_parse_if_statement() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "if (x > 0) { let y : i32 = 1; } else { let y : i32 = 2; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => match stmt.kind {
                StatementKind::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    assert!(!then_block.statements.is_empty());
                    assert!(else_block.is_some());
                }
                _ => panic!("Expected if statement"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_loop() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "for (var i : i32 = 0; i < 10; i++) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForLoop { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_in_rejected() {
        use axle_lexer::tokenize;

        use crate::Parser;

        // Only `for-of` exists; `in` is not a keyword, so the for-of
        // speculation fails and the classic-for fallback rejects too.
        let source = "for i in items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        assert!(parser.parse_statement().is_err());
    }

    #[test]
    fn test_parse_let_mut_is_writable() {
        use axle_ast::declaration::Mutability;
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        // `var x` is the reassignable spelling; `mut` is no binding marker.
        let source = "var x : i32 = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("`var` must parse");
        let StatementKind::VariableDecl(decl) = stmt.kind else {
            panic!("expected a variable declaration, got {:?}", stmt.kind);
        };
        assert_eq!(decl.mutability, Mutability::Mutable);
    }

    #[test]
    fn test_parse_let_plain_is_immutable() {
        use axle_ast::declaration::Mutability;
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        // `let x` is never re-bound: reassigning it is E0004 at sema.
        let source = "let x : i32 = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("`let x` must parse");
        let StatementKind::VariableDecl(decl) = stmt.kind else {
            panic!("expected a variable declaration, got {:?}", stmt.kind);
        };
        assert_eq!(decl.mutability, Mutability::Immutable);
    }

    #[test]
    fn test_parse_const_in_a_body_is_rejected() {
        use axle_lexer::tokenize;

        use crate::Parser;

        // `const` is a file-scope spelling; inside a body the immutable form is
        // a plain `let`, so the refusal names the keyword rather than leaving
        // the author with "unexpected token".
        let source = "const x : i32 = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let err = parser
            .parse_statement()
            .expect_err("a local `const` must be rejected");
        assert!(
            err.message.contains("local-binding"),
            "the message must name the keyword, got {:?}",
            err.message
        );
        assert!(err.hint.is_some(), "the refusal must carry the fix");
    }

    #[test]
    fn test_parse_let_mut_destructuring_is_writable() {
        use axle_ast::declaration::Mutability;
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        // One keyword covers every name: `var (a, b) = t;` binds two
        // reassignable locals.
        let source = "var (a, b) = t;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("`var (` must parse");
        let StatementKind::Destructure(decl) = stmt.kind else {
            panic!("expected a destructuring declaration, got {:?}", stmt.kind);
        };
        assert_eq!(decl.mutability, Mutability::Mutable);
        assert_eq!(decl.bindings.len(), 2);
    }

    #[test]
    fn test_parse_for_of_simple() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "for item of items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_of_destructure() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "for [key, value] of entries { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_loops_integration() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        // Test 1: for item of array
        let source1 = "for i of items { x = x + 1; }";
        let tokens1 = tokenize(source1).expect("Tokenize failed");
        let mut parser1 = Parser::new(tokens1);
        match parser1.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }))
            }
            Err(e) => panic!("Parse error for-of: {:?}", e),
        }

        // Test 2: for item of items
        let source2 = "for item of items { print(item); }";
        let tokens2 = tokenize(source2).expect("Tokenize failed");
        let mut parser2 = Parser::new(tokens2);
        match parser2.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }))
            }
            Err(e) => panic!("Parse error for-of: {:?}", e),
        }

        // Test 3: for [x, y] of pairs
        let source3 = "for [x, y] of pairs { sum = x + y; }";
        let tokens3 = tokenize(source3).expect("Tokenize failed");
        let mut parser3 = Parser::new(tokens3);
        match parser3.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }))
            }
            Err(e) => panic!("Parse error for-of destructure: {:?}", e),
        }
    }

    #[test]
    fn test_parse_while_loop() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "while (condition) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::While { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_return_statement() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "return 42;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Return { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_break_statement() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "break;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Break));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_continue_statement() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "continue;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Continue));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_defer_statement() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "defer cleanup();";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Defer { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_synchronized_with_lock_parses_to_synchronized() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let tokens = tokenize("synchronized (counter) { bump(); }").expect("Tokenize failed");
        let stmt = Parser::new(tokens)
            .parse_statement()
            .expect("a locked block must parse");
        assert!(matches!(stmt.kind, StatementKind::Synchronized { .. }));
    }

    #[test]
    fn test_parse_synchronized_without_lock_is_refused_with_canonical_message() {
        use axle_lexer::tokenize;

        use crate::messages;
        use crate::Parser;

        // A block with nothing to lock has no monitor to enter: the refusal
        // names the spelling that supplies one.
        let tokens = tokenize("synchronized { bump(); }").expect("Tokenize failed");
        let err = Parser::new(tokens)
            .parse_statement()
            .expect_err("a synchronized block without a lock must be refused");
        assert_eq!(err.message, messages::ERR_SYNCHRONIZED_REQUIRES_LOCK);
    }

    /// An ownership verb followed by a name is an expression statement; it is not
    /// the retired `Type name` declaration that two adjacent words would otherwise open.
    #[test]
    fn test_parse_ownership_verb_statements_are_expressions() {
        use axle_ast::expression::ExpressionKind;
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        for (source, is_verb) in [
            ("unshare s;", true),
            ("downgrade s;", true),
            ("upgrade w;", true),
            ("share x;", true),
            ("share ptr;", true),
        ] {
            let tokens = tokenize(source).expect("Tokenize failed");
            let stmt = Parser::new(tokens)
                .parse_statement()
                .unwrap_or_else(|e| panic!("`{source}` must parse: {e:?}"));
            let StatementKind::Expression(expr) = &stmt.kind else {
                panic!("`{source}` is an expression statement, got {:?}", stmt.kind);
            };
            assert_eq!(
                matches!(
                    expr.kind,
                    ExpressionKind::Share(_)
                        | ExpressionKind::Unshare(_)
                        | ExpressionKind::Downgrade(_)
                        | ExpressionKind::Upgrade(_)
                ),
                is_verb,
                "`{source}`"
            );
        }
    }

    #[test]
    fn test_parse_drop_statement_takes_bare_operand() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let tokens = tokenize("drop holder.buffer;").expect("Tokenize failed");
        let stmt = Parser::new(tokens)
            .parse_statement()
            .expect("a bare `drop` operand must parse");
        assert!(matches!(stmt.kind, StatementKind::Drop(_)));
    }

    #[test]
    fn test_parse_drop_statement_parenthesised_operand_is_refused() {
        use axle_lexer::tokenize;

        use crate::messages;
        use crate::Parser;

        let tokens = tokenize("drop(p);").expect("Tokenize failed");
        let err = Parser::new(tokens)
            .parse_statement()
            .expect_err("the call spelling of `drop` must be refused");
        assert_eq!(err.message, messages::ERR_DROP_OPERAND_PARENTHESISED);
    }

    #[test]
    fn test_parse_try_catch_name_first() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "try { risky(); } catch e : IOException { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                let StatementKind::TryCatch { catches, .. } = stmt.kind else {
                    panic!("Expected try-catch, got {:?}", stmt.kind);
                };
                assert_eq!(catches.len(), 1);
                assert_eq!(catches[0].variable_name, "e");
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_try_catch_c_style_rejected() {
        use axle_lexer::tokenize;

        use crate::Parser;

        // Axle spells catch as `catch e : T`; the parenthesized
        // `catch (T e)` form is a parse error.
        let source = "try { risky(); } catch (IOException e) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        assert!(
            parser.parse_statement().is_err(),
            "old C-style parenthesized catch must be a parse error"
        );
    }

    #[test]
    fn test_parse_try_catch_multi_catch() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "try { risky(); } catch e : IOException | ParseException { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                let StatementKind::TryCatch { catches, .. } = stmt.kind else {
                    panic!("Expected try-catch, got {:?}", stmt.kind);
                };
                assert_eq!(catches.len(), 1);
                assert_eq!(catches[0].exception_types.len(), 2, "union has two members");
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_throw_statement() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "throw IOException();";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Throw { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_i32_variable() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "let counter : atomic<i32> = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_i64_variable() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "let bigCounter : atomic<i64> = 1000;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_boolean_variable() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "let flag : atomic<bool> = true;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_multiple_atomic_variables() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "
            var a : atomic<i32> = 1;
            var b : atomic<i64> = 100;
            var c : atomic<bool> = false;
        ";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        // Parse first variable
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on first: {:?}", e),
        }

        // Parse second variable
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on second: {:?}", e),
        }

        // Parse third variable
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on third: {:?}", e),
        }
    }

    /// A binding whose type is an `atomic<T>` wrapper — the declaration is a
    /// `let`, `atomic` being a type and not a modifier keyword.
    #[test]
    fn test_parse_let_with_atomic_type() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "let INITIAL : atomic<i32> = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_multiple_atomic_types() {
        use axle_ast::statement::StatementKind;

        use axle_lexer::tokenize;

        use crate::Parser;

        // Test that atomic types work in variable declarations at statement level
        let source = "let v1 : atomic<i32> = 0; let v2 : atomic<i64> = 100;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        // Parse first statement
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on first: {:?}", e),
        }

        // Parse second statement
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on second: {:?}", e),
        }
    }

    // ── @vectorize / @unroll loop annotations ────────────────────────

    #[test]
    fn test_vectorize_for_of_parses_with_enable_hint() {
        use axle_ast::statement::StatementKind;
        use axle_ast::VectorizeHint;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "@vectorize for i of items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("parse @vectorize");
        let StatementKind::ForOf { vectorize_hint, .. } = stmt.kind else {
            panic!("expected ForOf, got {:?}", stmt.kind);
        };
        assert_eq!(vectorize_hint, Some(VectorizeHint::Enable));
    }

    #[test]
    fn test_vectorize_disable_for_loop_parses_with_disable_hint() {
        use axle_ast::statement::StatementKind;
        use axle_ast::VectorizeHint;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "@vectorize(disable) for (var i : i32 = 0; i < 4; i++) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("parse @vectorize(disable)");
        let StatementKind::ForLoop { vectorize_hint, .. } = stmt.kind else {
            panic!("expected ForLoop, got {:?}", stmt.kind);
        };
        assert_eq!(vectorize_hint, Some(VectorizeHint::Disable));
    }

    #[test]
    fn test_vectorize_width_parses_to_width_variant() {
        use axle_ast::statement::StatementKind;
        use axle_ast::VectorizeHint;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "@vectorize(width: 8) while (cond) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser
            .parse_statement()
            .expect("parse @vectorize(width: 8)");
        let StatementKind::While { vectorize_hint, .. } = stmt.kind else {
            panic!("expected While, got {:?}", stmt.kind);
        };
        assert_eq!(vectorize_hint, Some(VectorizeHint::Width(8)));
    }

    #[test]
    fn test_unroll_parses_to_unroll_variant() {
        use axle_ast::statement::StatementKind;
        use axle_ast::VectorizeHint;

        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "@unroll(4) for i of items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("parse @unroll(4)");
        let StatementKind::ForOf { vectorize_hint, .. } = stmt.kind else {
            panic!("expected ForOf, got {:?}", stmt.kind);
        };
        assert_eq!(vectorize_hint, Some(VectorizeHint::Unroll(4)));
    }

    #[test]
    fn test_unknown_loop_annotation_errors_cleanly() {
        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "@noinline for i of items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        assert!(
            parser.parse_statement().is_err(),
            "unknown annotation must be a parse error"
        );
    }

    #[test]
    fn test_unroll_zero_rejected() {
        use axle_lexer::tokenize;

        use crate::Parser;

        let source = "@unroll(0) for i of items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        assert!(
            parser.parse_statement().is_err(),
            "@unroll(0) must be a parse error"
        );
    }

    #[test]
    fn test_vectorize_on_non_loop_errors() {
        use axle_lexer::tokenize;

        use crate::Parser;

        // `@vectorize` must precede a loop — applied to a let
        // declaration it has to error rather than swallow the hint.
        let source = "@vectorize let x : i32 = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);
        assert!(
            parser.parse_statement().is_err(),
            "@vectorize on non-loop must be a parse error"
        );
    }

    // ── Missing-`;` recovery stays local to the block ────────────────

    #[test]
    fn test_parse_block_missing_semicolon_keeps_following_statements() {
        use axle_ast::declaration::DeclarationKind;

        use axle_lexer::tokenize;

        use crate::parse_recovering;

        // The `;` after `let x = 1` is missing. Recovery must record one
        // error yet keep the two following statements, rather than
        // dropping the rest of the block.
        let source = "fn f() : void { let x = 1  bar(x); let y = 2; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let (program, errors) = parse_recovering(tokens);
        let DeclarationKind::Function(fd) = &program.declarations[0].kind else {
            panic!("expected a function declaration");
        };
        assert_eq!(
            fd.body.statements.len(),
            3,
            "all three statements survive the missing `;`"
        );
        assert_eq!(errors.len(), 1, "exactly one missing-`;` error is recorded");
    }

    #[test]
    fn test_parse_missing_semicolon_still_errors() {
        use axle_lexer::tokenize;
        // Recovery must not make the compiler accept the file: the
        // non-recovering `parse` entry point still returns `Err`.
        let source = "fn f() : void { let x = 1  bar(x); let y = 2; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        assert!(
            crate::parse(tokens).is_err(),
            "a missing `;` must still be rejected by the compiler path"
        );
    }

    #[test]
    fn test_parse_missing_semicolon_preserves_later_declarations() {
        use axle_ast::declaration::DeclarationKind;

        use axle_lexer::tokenize;

        use crate::parse_recovering;

        // A `;` is missing inside `a`'s body. `b` and `C` must still be
        // recognised as their own top-level declarations, not swallowed
        // or mis-attributed.
        let source = "fn a() : void { let x = 1  bar(x); } fn b() : void { } class C { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let (program, errors) = parse_recovering(tokens);
        assert!(!errors.is_empty(), "the missing `;` is still recorded");
        let names: Vec<&str> = program
            .declarations
            .iter()
            .filter_map(|d| match &d.kind {
                DeclarationKind::Function(f) => Some(f.name.as_str()),
                DeclarationKind::Class(c) => Some(c.name.as_str()),
                _ => None,
            })
            .collect();
        assert!(names.contains(&"a"), "`a` parsed");
        assert!(names.contains(&"b"), "`b` parsed after the error");
        assert!(names.contains(&"C"), "`C` parsed after the error");
    }
}
