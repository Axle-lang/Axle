//! Integration tests for expression parsing.

#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use axle_ast::expression::{Expression, ExpressionKind, StringPart};

    use axle_lexer::tokenize;

    use crate::messages;
    use crate::parser::Parser;

    fn parse_expr_ok(source: &str) -> Expression {
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        parser.parse_expression().expect("Parse failed")
    }

    fn parse_expr_err(source: &str) -> crate::error::ParseError {
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        parser
            .parse_expression()
            .expect_err("the form must be refused")
    }

    /// `await all xs` is not a form of the language: the refusal names the one
    /// way to join a set of futures.
    #[test]
    fn test_await_all_is_refused_with_a_hint_naming_future_all() {
        let error = parse_expr_err("await all xs");
        assert_eq!(error.message, messages::ERR_AWAIT_ALL);
        assert_eq!(error.hint.as_deref(), Some(messages::HINT_AWAIT_ALL));
    }

    #[test]
    fn test_await_all_before_an_array_literal_is_refused() {
        for source in [
            "await all [a, b]",
            "await all[a, b]",
            "await all []",
            "await all [...xs]",
            "await all [spawn f(1, 2), spawn g()]",
            "await all [f(1, 2), xs[0]]",
            "await all [[a], b]",
        ] {
            let error = parse_expr_err(source);
            assert_eq!(error.message, messages::ERR_AWAIT_ALL, "{source}");
        }
    }

    /// A handle variable, or a function, literally named `all` is an ordinary
    /// operand wherever no set follows it.
    #[test]
    fn test_await_of_a_name_spelled_all_is_a_plain_await() {
        for source in [
            "await all",
            "await all.timeout(5)",
            "await all(xs)",
            "await all[0]",
            "await all[i + 1]",
            "await all[at(i, j)]",
            "await all[rows[i]]",
            "await all[(i)]",
            "await all[0].timeout(5)",
        ] {
            let expr = parse_expr_ok(source);
            assert!(matches!(expr.kind, ExpressionKind::Await(_)), "{source}");
        }
        let sum = parse_expr_ok("await all + 1");
        assert!(matches!(sum.kind, ExpressionKind::Binary { .. }));
    }

    /// The call spelling is the join.
    #[test]
    fn test_await_of_future_all_call_is_a_plain_await() {
        let expr = parse_expr_ok("await Future::all(xs)");
        assert!(matches!(expr.kind, ExpressionKind::Await(_)));
    }

    #[test]
    fn test_integer_literal() {
        let expr = parse_expr_ok("42");
        assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
    }

    #[test]
    fn test_binary_add() {
        let expr = parse_expr_ok("1 + 2");
        assert!(matches!(expr.kind, ExpressionKind::Binary { .. }));
    }

    #[test]
    fn test_ternary() {
        let expr = parse_expr_ok("a > b ? 1 : 2");
        assert!(matches!(expr.kind, ExpressionKind::Ternary { .. }));
    }

    #[test]
    fn test_function_call() {
        let expr = parse_expr_ok("foo(1, 2)");
        assert!(matches!(expr.kind, ExpressionKind::FunctionCall { .. }));
    }

    #[test]
    fn test_call_args_trailing_comma_parses_two_arguments() {
        // `f(a, b,)` closes the list, as `[a, b,]` and `P { x: 1, }` do.
        let expr = parse_expr_ok("foo(1, 2,)");
        let ExpressionKind::FunctionCall { args, .. } = expr.kind else {
            panic!("expected a call, got {:?}", expr.kind);
        };
        assert_eq!(args.len(), 2);
    }

    #[test]
    fn test_tuple_literal_trailing_comma_parses_two_elements() {
        // `(a, b,)` is a tuple, not a parenthesised expression: the comma is
        // what makes it one, and a trailing comma does not undo that.
        let expr = parse_expr_ok("(1, 2,)");
        let ExpressionKind::TupleInit(elements) = expr.kind else {
            panic!("expected a tuple, got {:?}", expr.kind);
        };
        assert_eq!(elements.len(), 2);
    }

    #[test]
    fn test_field_access() {
        let expr = parse_expr_ok("x.y");
        assert!(matches!(expr.kind, ExpressionKind::FieldAccess { .. }));
    }

    #[test]
    fn test_tuple_access_numeric_selector() {
        // `x.0` is a tuple element access, not a named field.
        let expr = parse_expr_ok("x.0");
        assert!(matches!(
            expr.kind,
            ExpressionKind::TupleAccess { index: 0, .. }
        ));
        let expr = parse_expr_ok("pair.1");
        assert!(matches!(
            expr.kind,
            ExpressionKind::TupleAccess { index: 1, .. }
        ));
    }

    #[test]
    fn test_tuple_access_chains_with_field() {
        // `a.0.b` — tuple element then a named field on the result.
        let expr = parse_expr_ok("a.0.b");
        let ExpressionKind::FieldAccess { object, field } = expr.kind else {
            panic!("expected outer FieldAccess, got {:?}", expr.kind);
        };
        assert_eq!(field, "b");
        assert!(matches!(
            object.kind,
            ExpressionKind::TupleAccess { index: 0, .. }
        ));
    }

    #[test]
    fn test_method_call() {
        let expr = parse_expr_ok("x.foo(42)");
        assert!(matches!(expr.kind, ExpressionKind::MethodCall { .. }));
    }

    #[test]
    fn test_array_init() {
        let expr = parse_expr_ok("[1, 2, 3]");
        assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
    }

    #[test]
    fn test_new_array_of_a_primitive_is_a_buffer_allocation() {
        let expr = parse_expr_ok("new i32[n + 1]");
        let ExpressionKind::NewArray { count, .. } = &expr.kind else {
            panic!("expected NewArray, got {:?}", expr.kind);
        };
        assert!(matches!(count.kind, ExpressionKind::Binary { .. }));
    }

    #[test]
    fn test_new_array_of_a_class_is_a_buffer_allocation() {
        let expr = parse_expr_ok("new Cell[8]");
        assert!(matches!(expr.kind, ExpressionKind::NewArray { .. }));
    }

    #[test]
    fn test_new_array_element_type_may_be_generic_or_an_array() {
        let generic = parse_expr_ok("new Pair<i64, f64>[4]");
        let ExpressionKind::NewArray { element_type, .. } = &generic.kind else {
            panic!("expected NewArray, got {:?}", generic.kind);
        };
        assert!(matches!(
            element_type,
            axle_ast::types::AxleType::Named { .. }
        ));
        let nested = parse_expr_ok("new i32[][n]");
        let ExpressionKind::NewArray { element_type, .. } = &nested.kind else {
            panic!("expected NewArray, got {:?}", nested.kind);
        };
        assert!(matches!(
            element_type,
            axle_ast::types::AxleType::Array { size: None, .. }
        ));
    }

    #[test]
    fn test_new_generic_class_call_is_not_a_buffer_allocation() {
        let expr = parse_expr_ok("new Box<i32>(8)");
        assert!(matches!(expr.kind, ExpressionKind::New { .. }));
    }

    #[test]
    fn test_new_array_with_an_unclosed_count_reports_the_count() {
        assert!(parse_expr_is_err("new i32[n"));
    }

    /// A name followed by `(` stays a constructor call: only `[` makes it a buffer.
    #[test]
    fn test_new_class_call_is_not_a_buffer_allocation() {
        let expr = parse_expr_ok("new Cell(8)");
        assert!(matches!(expr.kind, ExpressionKind::New { .. }));
    }

    #[test]
    fn typed_array_constructor_zero_init() {
        // `T[N]` with no fill expression — parser synthesises the
        // language default and routes to `ArrayRepeat`.
        let expr = parse_expr_ok("bool[81000]");
        let ExpressionKind::ArrayRepeat { value, count } = &expr.kind else {
            panic!("expected ArrayRepeat, got {:?}", expr.kind);
        };
        assert!(matches!(value.kind, ExpressionKind::BoolLiteral(false)));
        assert!(matches!(count.kind, ExpressionKind::IntLiteral(81000)));
    }

    #[test]
    fn typed_array_constructor_explicit_fill() {
        // `T[N](v)` parses the override fill argument.
        let expr = parse_expr_ok("i32[100](-1)");
        let ExpressionKind::ArrayRepeat { value, count } = &expr.kind else {
            panic!("expected ArrayRepeat");
        };
        // -1 lowers as Unary(Negate, IntLiteral(1)) at the AST level.
        assert!(matches!(value.kind, ExpressionKind::Unary { .. }));
        assert!(matches!(count.kind, ExpressionKind::IntLiteral(100)));
    }

    #[test]
    fn typed_array_constructor_distinguishes_from_index() {
        // `arr[5]` is still indexing, not the typed constructor — only
        // type-keyword tokens flip into constructor parsing.
        let expr = parse_expr_ok("arr[5]");
        assert!(matches!(expr.kind, ExpressionKind::IndexAccess { .. }));
    }

    fn parse_expr_is_err(source: &str) -> bool {
        match tokenize(source) {
            Ok(tokens) => Parser::new(tokens).parse_expression().is_err(),
            Err(_) => true,
        }
    }

    #[test]
    fn string_without_interpolation_is_a_plain_literal() {
        let expr = parse_expr_ok("\"hello world\"");
        assert!(matches!(expr.kind, ExpressionKind::StringLiteral(s) if s == "hello world"));
    }

    #[test]
    fn string_interpolation_splits_literal_and_expression_parts() {
        use axle_ast::expression::StringPart;
        let expr = parse_expr_ok("\"Hello ${name}!\"");
        let ExpressionKind::StringInterpolation(parts) = expr.kind else {
            panic!("expected StringInterpolation, got {:?}", expr.kind);
        };
        assert_eq!(parts.len(), 3);
        assert!(matches!(&parts[0], StringPart::Literal(s) if s == "Hello "));
        assert!(matches!(&parts[1], StringPart::Expression(_)));
        assert!(matches!(&parts[2], StringPart::Literal(s) if s == "!"));
    }

    #[test]
    fn string_interpolation_with_no_surrounding_literal() {
        use axle_ast::expression::StringPart;
        let expr = parse_expr_ok("\"${x}\"");
        let ExpressionKind::StringInterpolation(parts) = expr.kind else {
            panic!("expected StringInterpolation");
        };
        assert_eq!(parts.len(), 1);
        assert!(matches!(&parts[0], StringPart::Expression(_)));
    }

    #[test]
    fn string_interpolation_handles_multiple_holes() {
        use axle_ast::expression::StringPart;
        let expr = parse_expr_ok("\"a${x}b${y}c\"");
        let ExpressionKind::StringInterpolation(parts) = expr.kind else {
            panic!("expected StringInterpolation");
        };
        // a · ${x} · b · ${y} · c
        assert_eq!(parts.len(), 5);
        assert!(matches!(&parts[0], StringPart::Literal(s) if s == "a"));
        assert!(matches!(&parts[1], StringPart::Expression(_)));
        assert!(matches!(&parts[2], StringPart::Literal(s) if s == "b"));
        assert!(matches!(&parts[3], StringPart::Expression(_)));
        assert!(matches!(&parts[4], StringPart::Literal(s) if s == "c"));
    }

    #[test]
    fn string_interpolation_hole_parses_a_full_binary_expression() {
        // The `${…}` hole is re-entrantly lexed and parsed with a fresh
        // `Parser`; it must accept more than a bare identifier — a full
        // sub-expression tree.
        use axle_ast::expression::{BinaryOp, StringPart};
        let expr = parse_expr_ok("\"sum: ${a + b}\"");
        let ExpressionKind::StringInterpolation(parts) = expr.kind else {
            panic!("expected StringInterpolation, got {:?}", expr.kind);
        };
        assert_eq!(parts.len(), 2);
        assert!(matches!(&parts[0], StringPart::Literal(s) if s == "sum: "));
        let StringPart::Expression(hole) = &parts[1] else {
            panic!("expected an Expression part, got {:?}", parts[1]);
        };
        let ExpressionKind::Binary { left, op, right } = &hole.kind else {
            panic!("expected Binary, got {:?}", hole.kind);
        };
        assert_eq!(*op, BinaryOp::Add);
        assert!(matches!(&left.kind, ExpressionKind::Identifier(n) if n == "a"));
        assert!(matches!(&right.kind, ExpressionKind::Identifier(n) if n == "b"));
    }

    #[test]
    fn string_interpolation_hole_spans_the_source_it_was_written_in() {
        // The hole is read by a second lexer that counts from zero: left in
        // those coordinates the span addresses whatever sits at that offset,
        // so a diagnostic underlines an unrelated construct and a tool slicing
        // by it reads foreign bytes.
        let src = "\"hello ${name}!\"";
        let expr = parse_expr_ok(src);
        let ExpressionKind::StringInterpolation(parts) = &expr.kind else {
            panic!("expected StringInterpolation, got {:?}", expr.kind);
        };
        let StringPart::Expression(hole) = &parts[1] else {
            panic!("expected an Expression part, got {:?}", parts[1]);
        };
        let (start, end) = (hole.span.start() as usize, hole.span.end() as usize);
        assert_eq!(&src[start..end], "name", "the span must cover the hole");
    }

    /// What the first hole of the string `src` underlines.
    fn underlined_by_the_hole(src: &str) -> &str {
        let expr = parse_expr_ok(src);
        let ExpressionKind::StringInterpolation(parts) = &expr.kind else {
            panic!("expected StringInterpolation, got {:?}", expr.kind);
        };
        let hole = parts.iter().find_map(|part| match part {
            StringPart::Expression(hole) => Some(hole),
            StringPart::Literal(_) => None,
        });
        let span = hole.expect("the string has a hole").span;
        &src[span.start() as usize..span.end() as usize]
    }

    #[test]
    fn test_string_interpolation_hole_after_an_escape_keeps_its_span() {
        for src in [
            r#""a\tb ${name}""#,
            r#""\u{1F600}${name}""#,
            r"`\`${name}\``",
        ] {
            assert_eq!(underlined_by_the_hole(src), "name", "{src}");
        }
    }

    #[test]
    fn test_string_interpolation_hole_with_escaped_quotes_spans_the_hole() {
        // A byte of the code is then no longer a byte of the file, so the span
        // is the whole hole: coarse and true, where an offset would be precise
        // and wrong.
        let src = r#""a ${ f(\"x\") } b""#;
        assert_eq!(underlined_by_the_hole(src), r#" f(\"x\") "#);
    }

    #[test]
    fn test_string_interpolation_escaped_dollar_is_text() {
        for src in [r#""\${x}""#, r#""\u{24}{x}""#, r"`\${x}`"] {
            let expr = parse_expr_ok(src);
            assert!(
                matches!(&expr.kind, ExpressionKind::StringLiteral(text) if text == "${x}"),
                "{src}: {:?}",
                expr.kind
            );
        }
    }

    #[test]
    fn string_interpolation_hole_mints_ids_from_the_enclosing_parser() {
        // A sub-parser with a counter of its own restarts at zero and hands
        // out ids the enclosing parse has already given away, so two
        // unrelated nodes answer to the same one.
        let expr = parse_expr_ok("f(1) + \"${g(2)}\"");
        let mut ids = Vec::new();
        collect_ids(&expr, &mut ids);
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "node ids collided: {ids:?}");
    }

    /// Every node id in the tree, the interpolation holes included.
    fn collect_ids(e: &Expression, out: &mut Vec<u32>) {
        out.push(e.id.raw());
        match &e.kind {
            ExpressionKind::Binary { left, right, .. } => {
                collect_ids(left, out);
                collect_ids(right, out);
            }
            ExpressionKind::FunctionCall { callee, args, .. } => {
                collect_ids(callee, out);
                for a in args {
                    collect_ids(a, out);
                }
            }
            ExpressionKind::StringInterpolation(parts) => {
                for p in parts {
                    if let StringPart::Expression(hole) = p {
                        collect_ids(hole, out);
                    }
                }
            }
            _ => {}
        }
    }

    #[test]
    fn test_string_interpolation_hole_with_trailing_token_is_refused() {
        let tokens = tokenize("\"${a b}\"").expect("Lexer failed");
        let err = Parser::new(tokens)
            .parse_expression()
            .expect_err("a hole holding more than one expression must error");
        assert!(
            err.message.contains("after the expression inside `${…}`"),
            "got: {}",
            err.message
        );
    }

    #[test]
    fn test_string_interpolation_single_expression_hole_parses() {
        let tokens = tokenize("\"${a + b}\"").expect("Lexer failed");
        Parser::new(tokens)
            .parse_expression()
            .expect("one expression filling the hole is accepted");
    }

    #[test]
    fn test_string_interpolation_hole_closes_after_a_brace_inside_a_nested_string() {
        use axle_ast::expression::StringPart;
        let expr = parse_expr_ok(r#""a${ \"}\" }b""#);
        let ExpressionKind::StringInterpolation(parts) = expr.kind else {
            panic!("expected StringInterpolation, got {:?}", expr.kind);
        };
        assert_eq!(parts.len(), 3);
        assert!(matches!(&parts[0], StringPart::Literal(s) if s == "a"));
        assert!(matches!(&parts[1], StringPart::Expression(_)));
        assert!(matches!(&parts[2], StringPart::Literal(s) if s == "b"));
    }

    #[test]
    fn postfix_bang_on_identifier_is_rejected_as_capture() {
        // A trailing `!` is the reserved capture-into-Result surface; it
        // must report the signposted message, not a generic parse error.
        let tokens = tokenize("value!").expect("Lexer failed");
        let err = Parser::new(tokens)
            .parse_expression()
            .expect_err("a trailing `!` has no lowering");
        assert_eq!(err.message, messages::ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED);
    }

    #[test]
    fn postfix_bang_after_a_call_is_rejected() {
        assert!(parse_expr_is_err("read()!"));
    }

    #[test]
    fn prefix_bang_negation_is_unaffected_by_the_postfix_guard() {
        // The prefix `!` (logical not) is consumed in `parse_prefix` before
        // the postfix loop, so the guard must not touch it.
        let expr = parse_expr_ok("!flag");
        assert!(matches!(expr.kind, ExpressionKind::Unary { .. }));
    }

    #[test]
    fn not_equal_operator_is_unaffected_by_the_postfix_guard() {
        // `!=` lexes as a single `NotEqual` token, never `Not`.
        let expr = parse_expr_ok("a != b");
        assert!(matches!(expr.kind, ExpressionKind::Binary { .. }));
    }

    #[test]
    fn string_interpolation_lex_error_inside_hole_surfaces_real_span() {
        // A byte the lexer rejects (no token starts with it) inside a
        // `${…}` hole must still produce a real, non-dummy `Span` — a
        // caller rendering this diagnostic must never fall back to
        // `<synthetic>` because the remap step lost the position.
        let tokens = tokenize("\"x${#}y\"").expect("Lexer failed");
        let err = Parser::new(tokens)
            .parse_expression()
            .expect_err("no token starts with `#`");
        assert!(
            err.message.contains("unexpected character"),
            "got: {}",
            err.message
        );
        assert!(
            !err.span.is_synthetic(),
            "the remapped span must stay a real Source span, got {:?}",
            err.span
        );
    }

    /// Field shorthand expands in the parser: `Vec3 { x, y, z }` produces the
    /// same three `FieldInit`s the long form does, each valued by an
    /// identifier of the field's own name. Nothing downstream sees a
    /// difference, which is why the expansion belongs here and not in sema.
    #[test]
    fn test_struct_init_field_shorthand_expands_to_same_named_identifiers() {
        let expr = parse_expr_ok("Vec3 { x, y, z }");
        let ExpressionKind::StructInit { fields, .. } = expr.kind else {
            panic!("expected a StructInit, got {:?}", expr.kind);
        };
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["x", "y", "z"]);
        for f in &fields {
            match &f.value.kind {
                ExpressionKind::Identifier(id) => assert_eq!(id, &f.name),
                other => panic!("shorthand value must be its own name, got {other:?}"),
            }
        }
    }

    /// Shorthand and long form mix inside one literal, and a trailing comma
    /// closes an all-shorthand list.
    #[test]
    fn test_struct_init_mixes_shorthand_with_explicit_values() {
        let ExpressionKind::StructInit { fields, .. } = parse_expr_ok("Mix { a, b: 20 }").kind
        else {
            panic!("expected a StructInit");
        };
        assert!(matches!(
            fields[0].value.kind,
            ExpressionKind::Identifier(_)
        ));
        assert!(matches!(
            fields[1].value.kind,
            ExpressionKind::IntLiteral(20)
        ));

        let ExpressionKind::StructInit { fields, .. } = parse_expr_ok("Vec3 { x, y, }").kind else {
            panic!("a trailing comma must still close a shorthand literal");
        };
        assert_eq!(fields.len(), 2);
    }

    /// The shorthand lookahead must not swallow a brace that opens a BLOCK.
    /// A `{` after an identifier opens the construct's body, and the head
    /// stays a bare identifier — the reading that has to survive, since it is
    /// the one a literal would steal.
    ///
    /// Written through the real constructs and not through a bare expression:
    /// the restriction is a property of the *position*, so a head parsed
    /// outside its construct is not the situation being checked.
    #[test]
    fn test_head_before_a_block_stays_a_bare_identifier() {
        for source in [
            "match c { Red => 1, Green => 2 }",
            "if ready { k = 1; }",
            "while flag { run(); }",
            "for x of items { run(); }",
        ] {
            let head = parse_head_ok(source);
            assert!(
                matches!(head.kind, ExpressionKind::Identifier(_)),
                "`{source}` must keep a bare identifier at its head, got {:?}",
                head.kind
            );
        }
    }

    /// A parenthesis ends the ambiguity, so a literal is readable at a head
    /// again — both as the head itself and inside a call written in one.
    #[test]
    fn test_a_bracket_inside_a_head_readmits_a_literal() {
        let head = parse_head_ok("if (P { a: 1 }) { run(); }");
        assert!(
            matches!(head.kind, ExpressionKind::StructInit { .. }),
            "a parenthesised head is a literal again, got {:?}",
            head.kind
        );

        let head = parse_head_ok("if check(P { a: 1 }) { run(); }");
        let ExpressionKind::FunctionCall { args, .. } = &head.kind else {
            panic!("expected a call at the head, got {:?}", head.kind);
        };
        assert!(
            matches!(
                args.first().map(|a| &a.kind),
                Some(ExpressionKind::StructInit { .. })
            ),
            "a call's argument is bracketed, so the literal reads: {:?}",
            args.first().map(|a| &a.kind)
        );
    }

    /// The empty literal, which is what a struct whose fields all carry a
    /// default is written as. No content to read, so only the position can
    /// answer — and outside a head there is nothing else it could mean.
    #[test]
    fn test_empty_struct_literal_parses_outside_a_head() {
        let expr = parse_expr_ok("Opts { }");
        let ExpressionKind::StructInit {
            name,
            fields,
            spread,
            ..
        } = &expr.kind
        else {
            panic!("`Opts {{ }}` is a literal, got {:?}", expr.kind);
        };
        assert_eq!(name, "Opts");
        assert!(fields.is_empty(), "no field is named");
        assert!(spread.is_none(), "no base is spread");
    }

    /// The head of `if` / `while` / `match` / `for … of` in `source`.
    fn parse_head_ok(source: &str) -> Expression {
        use axle_ast::statement::StatementKind;
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        let stmt = parser.parse_statement().expect("Parse failed");
        match stmt.kind {
            StatementKind::If { condition, .. } | StatementKind::While { condition, .. } => {
                condition
            }
            StatementKind::ForOf { iterable, .. } => iterable,
            // A `match` statement is the expression form, wrapped.
            StatementKind::Expression(Expression {
                kind: ExpressionKind::Match { value, .. },
                ..
            }) => *value,
            other => panic!("`{source}` did not parse as a construct with a head: {other:?}"),
        }
    }
}
