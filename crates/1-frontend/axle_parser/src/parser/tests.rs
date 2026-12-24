//! Parser infrastructure tests.

use axle_ast::declaration::{ClassMember, DeclarationKind};
use axle_ast::expression::{BinaryOp, ExpressionKind, LambdaBody};
use axle_ast::Span;

use axle_lexer::token::kw;
use axle_lexer::{tokenize, SpannedToken, Token};

use super::Parser;
use crate::error::ParseError;
use crate::messages;
use crate::operator::{
    compound_to_binary_op, infix_binding_power, postfix_binding_power, prefix_binding_power,
};

#[test]
fn test_parser_creation() {
    let tokens = vec![];
    let parser = Parser::new(tokens);
    assert_eq!(parser.pos, 0);
    assert_eq!(parser.errors.len(), 0);
}

#[test]
fn test_simple_parser() {
    let parser = Parser::new(vec![]);
    assert_eq!(parser.pos(), 0);
}

#[test]
fn test_parser_with_token() {
    let spanned = SpannedToken {
        token: Token::IntLiteral(42),
        span: Span::new(0, 2),
    };
    let parser = Parser::new(vec![spanned]);
    assert_eq!(parser.pos(), 0);
}

#[test]
fn test_previous_span_before_the_first_token_is_a_real_span() {
    let first = Span::new(7, 9);
    let parser = Parser::new(vec![SpannedToken {
        token: Token::IntLiteral(42),
        span: first,
    }]);
    assert_eq!(parser.previous_span(), first);
}

#[test]
fn test_advance_past_the_end_keeps_the_last_token_span() {
    let last = Span::new(3, 3);
    let mut parser = Parser::new(vec![SpannedToken {
        token: Token::Eof,
        span: last,
    }]);
    parser.advance();
    parser.advance();
    assert!(parser.is_at_end());
    assert_eq!(parser.current_span(), last);
    assert_eq!(parser.previous_span(), last);
}

#[test]
fn test_parse_int_literal() {
    let tokens = vec![
        SpannedToken::new(Token::IntLiteral(42), Span::new(0, 2)),
        SpannedToken::new(Token::Eof, Span::new(2, 2)),
    ];

    let mut parser = Parser::new(tokens);
    match parser.parse_expression() {
        Ok(expr) => {
            assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
        }
        Err(e) => {
            panic!("Parse error: {:?}", e);
        }
    }
}

fn parse_expr_str(src: &str) -> ExpressionKind {
    let tokens = axle_lexer::tokenize(src).expect("source lexes");
    let mut parser = Parser::new(tokens);
    parser
        .parse_expression()
        .unwrap_or_else(|e| panic!("parse error on {src:?}: {e:?}"))
        .kind
}

#[test]
fn test_parse_lambda_block_body_produces_block() {
    // `(x : i32) => { x }` — a block body, distinct from an expression body.
    let kind = parse_expr_str("(x : i32) => { x }");
    let ExpressionKind::Lambda { params, body, .. } = kind else {
        panic!("expected a Lambda, got {kind:?}");
    };
    assert_eq!(params.len(), 1);
    assert!(
        matches!(body, LambdaBody::Block(_)),
        "a `=> {{ … }}` lambda must carry a Block body"
    );
}

#[test]
fn test_parse_lambda_expression_body_produces_expression() {
    let kind = parse_expr_str("(a, b) => a - b");
    let ExpressionKind::Lambda { body, params, .. } = kind else {
        panic!("expected a Lambda, got {kind:?}");
    };
    assert_eq!(params.len(), 2);
    assert!(matches!(body, LambdaBody::Expression(_)));
}

#[test]
fn test_binding_power_assignment() {
    assert_eq!(infix_binding_power(&Token::Assign), Some((2, 1)));
}

#[test]
fn test_binding_power_add() {
    assert_eq!(infix_binding_power(&Token::Plus), Some((21, 22)));
}

#[test]
fn test_binding_power_multiply() {
    assert_eq!(infix_binding_power(&Token::Star), Some((23, 24)));
}

#[test]
fn test_binding_power_or() {
    assert_eq!(infix_binding_power(&Token::Or), Some((5, 6)));
}

#[test]
fn test_prefix_binding_power() {
    assert_eq!(prefix_binding_power(&Token::Minus), Some(27));
    assert_eq!(prefix_binding_power(&Token::Not), Some(27));
}

#[test]
fn test_postfix_binding_power() {
    assert_eq!(postfix_binding_power(&Token::PlusPlus), Some(28));
    assert_eq!(postfix_binding_power(&Token::Dot), Some(29));
}

#[test]
fn test_token_to_binary_op_with_span() {
    let parser = Parser::new(vec![]);
    assert_eq!(
        parser.token_to_binary_op_with_span(&Token::Plus).unwrap(),
        BinaryOp::Add
    );
    assert_eq!(
        parser.token_to_binary_op_with_span(&Token::Star).unwrap(),
        BinaryOp::Mul
    );
    assert_eq!(
        parser.token_to_binary_op_with_span(&Token::EqEq).unwrap(),
        BinaryOp::Eq
    );
}

#[test]
fn test_compound_to_binary_op() {
    assert_eq!(
        compound_to_binary_op(&Token::PlusAssign).unwrap(),
        BinaryOp::Add
    );
    assert_eq!(
        compound_to_binary_op(&Token::StarAssign).unwrap(),
        BinaryOp::Mul
    );
    // Bitwise compound assignments map to their bitwise binary op.
    assert_eq!(
        compound_to_binary_op(&Token::AmpAssign).unwrap(),
        BinaryOp::BitAnd
    );
    assert_eq!(
        compound_to_binary_op(&Token::PipeAssign).unwrap(),
        BinaryOp::BitOr
    );
    assert_eq!(
        compound_to_binary_op(&Token::CaretAssign).unwrap(),
        BinaryOp::BitXor
    );
    assert_eq!(
        compound_to_binary_op(&Token::ShlAssign).unwrap(),
        BinaryOp::ShiftLeft
    );
    assert_eq!(
        compound_to_binary_op(&Token::ShrAssign).unwrap(),
        BinaryOp::ShiftRight
    );
    assert_eq!(
        compound_to_binary_op(&Token::UShrAssign).unwrap(),
        BinaryOp::UShiftRight
    );
    // Short-circuit compound assignments map to their logical /
    // nullish binary op.
    assert_eq!(
        compound_to_binary_op(&Token::AndAssign).unwrap(),
        BinaryOp::And
    );
    assert_eq!(
        compound_to_binary_op(&Token::OrAssign).unwrap(),
        BinaryOp::Or
    );
    assert_eq!(
        compound_to_binary_op(&Token::CoalesceAssign).unwrap(),
        BinaryOp::NullCoalesce
    );
}

// ============================================================================
// ATOMIC TYPE AND VISIBILITY TESTS
// ============================================================================

#[test]
fn test_atomic_type_parsing_i32() {
    let source = "atomic<i32>";
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    let mut parser = Parser::new(tokens);

    match parser.parse_type() {
        Ok(ty) => {
            // Verify atomic is parsed as a generic type.
            assert!(format!("{:?}", ty).contains("atomic"));
        }
        Err(e) => panic!("Type parse error: {:?}", e),
    }
}

#[test]
fn test_atomic_type_parsing_i64() {
    let source = "atomic<i64>";
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    let mut parser = Parser::new(tokens);

    match parser.parse_type() {
        Ok(ty) => {
            assert!(format!("{:?}", ty).contains("atomic"));
        }
        Err(e) => panic!("Type parse error: {:?}", e),
    }
}

#[test]
fn test_atomic_type_parsing_boolean() {
    let source = "atomic<bool>";
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    let mut parser = Parser::new(tokens);

    match parser.parse_type() {
        Ok(ty) => {
            assert!(format!("{:?}", ty).contains("atomic"));
        }
        Err(e) => panic!("Type parse error: {:?}", e),
    }
}

#[test]
fn test_atomic_type_parsing_string() {
    let source = "atomic<string>";
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    let mut parser = Parser::new(tokens);

    match parser.parse_type() {
        Ok(ty) => {
            assert!(format!("{:?}", ty).contains("atomic"));
        }
        Err(e) => panic!("Type parse error: {:?}", e),
    }
}

fn type_of(source: &str) -> axle_ast::types::AxleType {
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    Parser::new(tokens).parse_type().expect("the type parses")
}

/// A lone parenthesised type groups: `(T | null)[]` is an array whose elements
/// may be empty, not an array of one-element tuples.
#[test]
fn test_parenthesised_nullable_groups_into_an_array_of_nullable_elements() {
    let axle_ast::types::AxleType::Array { element_type, .. } = type_of("(i32 | null)[]") else {
        panic!("an array type");
    };
    assert!(matches!(
        *element_type,
        axle_ast::types::AxleType::Nullable(_)
    ));
}

/// A one-element tuple keeps its comma, so grouping takes nothing from it.
#[test]
fn test_one_element_tuple_keeps_its_trailing_comma() {
    assert!(matches!(
        type_of("(i32,)"),
        axle_ast::types::AxleType::Tuple(types, _) if types.len() == 1
    ));
}

/// A named element is a tuple even when alone: the name is the tuple's.
#[test]
fn test_named_single_element_stays_a_tuple() {
    assert!(matches!(
        type_of("(w: i32)"),
        axle_ast::types::AxleType::Tuple(types, _) if types.len() == 1
    ));
}

#[test]
fn test_const_keyword_lexes() {
    let source = "const";
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    assert_eq!(tokens.len(), 2); // const + EOF
    assert!(matches!(tokens[0].token, Token::Const));
}

// ============================================================================
// SINGLE-FORM FUNCTION SYNTAX — `fn name() : T` is the only accepted form
// ============================================================================

#[test]
fn test_parse_fn_first_colon_return_accepted() {
    let tokens =
        axle_lexer::tokenize("fn add(a : i32, b : i32) : i32 { return a + b; }").expect("tokenize");
    assert!(crate::parse(tokens).is_ok());
}

#[test]
fn test_parse_arrow_return_marker_rejected() {
    // Only `:` introduces a return type; `->` is rejected.
    let tokens = axle_lexer::tokenize("fn f() -> i32 { return 0; }").expect("tokenize");
    assert!(crate::parse(tokens).is_err());
}

#[test]
fn test_parse_type_first_function_rejected() {
    // A function must use the `fn` form; a leading type keyword is not one.
    let tokens =
        axle_lexer::tokenize("i32 add(a : i32, b : i32) { return a + b; }").expect("tokenize");
    assert!(crate::parse(tokens).is_err());
}

#[test]
fn test_parse_question_in_a_lambda_body_names_the_operator() {
    // The lambda body is parsed under speculation; the refusal that names `?`
    // must reach the author instead of the parenthesis branch's
    // "expected `)`" about the parameter list.
    let tokens = axle_lexer::tokenize("fn main() : i32 { let f = (x : i32) => g(x)?; return 0; }")
        .expect("tokenize");
    let errors = crate::parse(tokens).expect_err("`?` in propagation position is refused");
    assert!(
        errors.iter().any(|e| e.is_signposted()),
        "the named refusal must survive the rollback, got {errors:?}"
    );
    assert!(
        errors
            .iter()
            .all(|e| !e.to_string().contains("expected `)`")),
        "no error may blame the parameter list, got {errors:?}"
    );
}

#[test]
fn test_parse_question_in_a_for_of_header_names_the_operator() {
    // The untyped `for (… of …)` form is one of three speculative attempts; a
    // named refusal raised while parsing its iterable must be reported rather
    // than discarded for the classic-`for` branch's error about the pattern.
    let tokens = axle_lexer::tokenize("fn main() : i32 { for (x of g(x)?) { } return 0; }")
        .expect("tokenize");
    let errors = crate::parse(tokens).expect_err("`?` in propagation position is refused");
    assert_eq!(
        errors.len(),
        1,
        "the named refusal is the only error, got {errors:?}"
    );
    assert!(
        errors[0].is_signposted() && errors[0].message.contains("`?`"),
        "the error names the operator, got {errors:?}"
    );
}

#[test]
fn test_parse_question_in_an_annotation_argument_names_the_operator() {
    // A `key = value` annotation argument is speculative too. Here the
    // positional fallback re-parses the whole `x = g(y)?` and reaches the same
    // refusal, so the test locks the site's verdict rather than pinning a loss:
    // the named refusal must be the one error, whichever arm produced it.
    let tokens = axle_lexer::tokenize("@foo(x = g(y)?) fn main() { }").expect("tokenize");
    let errors = crate::parse(tokens).expect_err("`?` in propagation position is refused");
    assert_eq!(
        errors.len(),
        1,
        "the named refusal is the only error, got {errors:?}"
    );
    assert!(
        errors[0].is_signposted() && errors[0].message.contains("`?`"),
        "the error names the operator, got {errors:?}"
    );
}

// ============================================================================
// SINGLE BRANCHING CONSTRUCT — `match` is the only cases form; no `switch`
// ============================================================================

#[test]
fn test_parse_switch_statement_rejected() {
    // `switch` / `case` / `default` are not keywords; the C-style
    // switch statement does not parse — `match` is the cases construct.
    let src = "fn main() : void { switch (1) { case 1: { } default: { } } }";
    let tokens = axle_lexer::tokenize(src).expect("tokenize");
    assert!(crate::parse(tokens).is_err());
}

// ============================================================================
// `inline` is not a keyword
// ============================================================================

#[test]
fn test_parse_inline_before_fn_is_rejected() {
    let tokens = axle_lexer::tokenize("inline fn f() : i32 { return 0; }").expect("tokenize");
    assert!(crate::parse(tokens).is_err());
}

// ============================================================================
// `readonly` field modifier (replaces `final`) — parsed onto `is_readonly`
// ============================================================================

#[test]
fn test_parse_readonly_field_sets_flag() {
    let src = "class C { readonly x : i32, y : i32 }";
    let prog = crate::parse(axle_lexer::tokenize(src).expect("tokenize")).expect("parse");
    let DeclarationKind::Class(c) = &prog.declarations[0].kind else {
        panic!("expected a class declaration");
    };
    let fields: Vec<&axle_ast::declaration::StructField> = c
        .members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Field(f) => Some(f),
            _ => None,
        })
        .collect();
    assert!(fields[0].is_readonly, "`readonly x` should set is_readonly");
    assert!(!fields[1].is_readonly, "plain `y` should not be readonly");
}

// ============================================================================
// `cursor.rs` — glued `>` splitting, arm arrow, variable-decl predicate
// ============================================================================

fn one_token_parser(token: Token) -> Parser {
    Parser::new(vec![
        SpannedToken::new(token, Span::new(0, 1)),
        SpannedToken::new(Token::Eof, Span::new(1, 1)),
    ])
}

#[test]
fn test_expect_generic_close_splits_shift_right_into_greater() {
    // The lexer fuses `Point<Shared<T>>`'s two `>` into one `ShiftRight`;
    // the inner `expect_generic_close` consumes one `>` worth and rewrites
    // the token to a bare `Greater`, leaving `pos` for the outer level.
    let mut parser = one_token_parser(Token::ShiftRight);
    assert!(parser.expect_generic_close().is_ok());
    assert_eq!(parser.pos(), 0, "the rewritten token is not yet consumed");
    assert_eq!(*parser.peek(), Token::Greater);
}

#[test]
fn test_expect_generic_close_splits_greater_eq_into_assign() {
    // `Vec<i32>= …` glues the close and the assignment into `GreaterEq`;
    // the remainder after peeling one `>` is a bare `=`.
    let mut parser = one_token_parser(Token::GreaterEq);
    assert!(parser.expect_generic_close().is_ok());
    assert_eq!(*parser.peek(), Token::Assign);
}

#[test]
fn test_expect_generic_close_consumes_plain_greater() {
    let mut parser = one_token_parser(Token::Greater);
    assert!(parser.expect_generic_close().is_ok());
    assert_eq!(parser.pos(), 1, "a bare `>` is fully consumed");
}

#[test]
fn test_expect_generic_close_errs_on_non_greater_token() {
    let mut parser = one_token_parser(Token::Plus);
    let err = parser
        .expect_generic_close()
        .expect_err("`+` cannot close a generic");
    assert!(err.message.contains("expected"));
}

#[test]
fn test_expect_arm_arrow_errs_on_non_fat_arrow_with_canonical_message() {
    let mut parser = one_token_parser(Token::Colon);
    let err = parser
        .expect_arm_arrow()
        .expect_err("`:` is not the arm arrow");
    assert_eq!(err.message, messages::ERR_EXPECTED_ARM_ARROW);
}

#[test]
fn test_expect_arm_arrow_accepts_fat_arrow() {
    let mut parser = one_token_parser(Token::FatArrow);
    assert!(parser.expect_arm_arrow().is_ok());
    assert_eq!(parser.pos(), 1);
}

#[test]
fn test_is_variable_decl_start_true_for_generic_type_name() {
    // `ArrayList<T> xs` — an identifier followed by `<` is the generic-type
    // shape of a variable declaration start.
    let tokens = vec![
        SpannedToken::new(Token::Identifier("ArrayList".to_string()), Span::new(0, 9)),
        SpannedToken::new(Token::Less, Span::new(9, 10)),
        SpannedToken::new(Token::Eof, Span::new(10, 10)),
    ];
    let parser = Parser::new(tokens);
    assert!(parser.is_variable_decl_start());
}

#[test]
fn test_is_variable_decl_start_false_for_bare_call_expression() {
    // `foo(1)` — an identifier followed by `(` starts a call, not a
    // variable declaration.
    let tokens = vec![
        SpannedToken::new(Token::Identifier("foo".to_string()), Span::new(0, 3)),
        SpannedToken::new(Token::LParen, Span::new(3, 4)),
        SpannedToken::new(Token::Eof, Span::new(4, 4)),
    ];
    let parser = Parser::new(tokens);
    assert!(!parser.is_variable_decl_start());
}

#[test]
fn test_expect_identifier_accepts_contextual_keywords_with_lexer_spelling() {
    // `ptr` / `new` / `self` double as identifiers
    // in the few grammar spots that allow it; the returned text must be
    // the exact lexer spelling, not a hand-typed copy that could drift.
    assert_eq!(
        one_token_parser(Token::Ptr).expect_identifier().unwrap(),
        kw::PTR
    );
    assert_eq!(
        one_token_parser(Token::New).expect_identifier().unwrap(),
        kw::NEW
    );
}

#[test]
fn test_expect_identifier_rejects_non_identifier_token() {
    let err = one_token_parser(Token::Plus)
        .expect_identifier()
        .expect_err("`+` is not an identifier");
    assert!(err.message.contains("expected an identifier"));
}

fn recover(src: &str) -> (axle_ast::program::Program, Vec<crate::error::ParseError>) {
    let tokens = axle_lexer::tokenize(src).expect("source lexes");
    crate::parse_recovering(tokens)
}

#[test]
fn test_synchronize_stops_at_exception_declaration() {
    let (program, errors) = recover("fn broken( { }\nexception Boom {}\n");
    assert!(!errors.is_empty(), "the malformed function is reported");
    assert!(
        program
            .declarations
            .iter()
            .any(|d| matches!(d.kind, DeclarationKind::Exception(_))),
        "the `exception` after the bad declaration must survive resynchronisation"
    );
}

#[test]
fn test_synchronize_stops_at_impl_block() {
    let (program, _errors) =
        recover("fn broken( { }\nimpl Marker for i32 { fn size(self) : i32 { return 1; } }\n");
    assert!(
        program
            .declarations
            .iter()
            .any(|d| matches!(d.kind, DeclarationKind::Impl(_))),
        "the `impl` after the bad declaration must be parsed as an impl, not skipped"
    );
    assert!(
        !program
            .declarations
            .iter()
            .any(|d| matches!(d.kind, DeclarationKind::Function(_))),
        "a method of the impl must not resurface as a top-level function"
    );
}

#[test]
fn test_parse_program_empty_source_span_is_empty() {
    let (program, errors) = recover("");
    assert!(errors.is_empty());
    assert_eq!(program.span.end(), 0, "an empty file has an empty extent");
}

#[test]
fn test_parse_struct_literal_field_span_covers_name_and_value() {
    let kind = parse_expr_str("Point { x: 1, y: 22 }");
    let ExpressionKind::StructInit { fields, .. } = kind else {
        panic!("expected a StructInit, got {kind:?}");
    };
    let src = "Point { x: 1, y: 22 }";
    let covered: Vec<&str> = fields
        .iter()
        .map(|f| &src[f.span.start() as usize..f.span.end() as usize])
        .collect();
    assert_eq!(covered, ["x: 1", "y: 22"]);
}

#[test]
fn test_discard_statement_restores_split_tokens() {
    let tokens = axle_lexer::tokenize("a >> b").expect("source lexes");
    let glued: Vec<Token> = tokens.iter().map(|t| t.token.clone()).collect();
    let mut parser = Parser::new(tokens);
    let splits_at_start = parser.token_splits.len();
    parser.token_splits.push((1, Token::ShiftRight));
    parser.tokens[1].token = Token::Greater;
    parser.discard_statement_from(0, splits_at_start);
    let after: Vec<Token> = parser.tokens.iter().map(|t| t.token.clone()).collect();
    assert_eq!(after, glued);
}

#[test]
fn test_parse_tuple_index_too_large_points_at_the_literal() {
    let src = "t.4294967296";
    let tokens = axle_lexer::tokenize(src).expect("source lexes");
    let err = Parser::new(tokens)
        .parse_expression()
        .expect_err("the index does not fit in u32");
    assert_eq!(
        &src[err.span.start() as usize..err.span.end() as usize],
        "4294967296"
    );
}

/// The errors `body` earns inside a function that is followed by another one.
fn errors_in_body(body: &str) -> Vec<ParseError> {
    let source = format!("fn first() : i32 {{ {body} return 0; }} fn last() : void {{ }}");
    let (program, errors) = crate::parse_recovering(tokenize(&source).expect("lex"));
    assert_eq!(program.declarations.len(), 2, "both functions stay: {body}");
    errors
}

/// The rest of a refused statement is not read as statements of its own.
#[test]
fn test_malformed_statement_earns_one_error() {
    for body in [
        "let b = S { ...a, x: 3 };",
        "let a = (1 + 2; let c = 3;",
        "let a = f(1 2, { x: 3 }, 4);",
        "retrun a;",
        "i32 a = 3; let b = a;",
    ] {
        let errors = errors_in_body(body);
        assert_eq!(errors.len(), 1, "{body}: {errors:?}");
    }
}

#[test]
fn test_misspelt_keyword_names_the_keyword() {
    let errors = errors_in_body("retrun a;");
    assert_eq!(errors[0].hint.as_deref(), Some("did you mean `return`?"));
}

#[test]
fn test_declaration_without_let_shows_the_form_with_its_name() {
    let errors = errors_in_body("i32 count = 3;");
    let hint = errors[0].hint.as_deref().unwrap_or_default();
    assert!(hint.contains("`let count : T = value`"), "{hint}");
}

#[test]
fn test_parameter_type_before_its_name_shows_the_order() {
    for (source, expected) in [
        ("fn f(i32 a) : i32 { return a; }", "write `a : i32`"),
        (
            "fn f(a : i32, Point p) : i32 { return a; }",
            "write `p : Point`",
        ),
    ] {
        let errors = crate::parse(tokenize(source).expect("lex")).expect_err("refused");
        assert_eq!(errors[0].hint.as_deref(), Some(expected));
    }
}

#[test]
fn test_where_clause_on_a_free_function_shows_the_bound_form() {
    let source = "fn f<T>(x : T) : i32 where T : Area { return 1; }";
    let errors = crate::parse(tokenize(source).expect("lex")).expect_err("refused");
    assert_eq!(errors[0].message, "`where` clauses are not supported");
}
