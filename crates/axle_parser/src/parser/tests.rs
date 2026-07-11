//! Parser infrastructure tests.

use super::Parser;
use crate::operator::{
    compound_to_binary_op, infix_binding_power, postfix_binding_power, prefix_binding_power,
};
use axle_ast::{BinaryOp, ExpressionKind, Span};
use axle_lexer::{SpannedToken, Token};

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
        matches!(body, axle_ast::LambdaBody::Block(_)),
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
    assert!(matches!(body, axle_ast::LambdaBody::Expression(_)));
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

#[test]
fn test_const_volatile_keywords() {
    let source = "const volatile";
    let tokens = axle_lexer::tokenize(source).expect("Tokenize failed");
    assert_eq!(tokens.len(), 3); // const + volatile + EOF
    assert!(matches!(tokens[0].token, Token::Const));
    assert!(matches!(tokens[1].token, Token::Volatile));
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
// `inline fn` — keyword modifier wired onto the AST `is_inline` flag
// ============================================================================

#[test]
fn test_parse_inline_fn_sets_is_inline() {
    let tokens = axle_lexer::tokenize("inline fn f() : i32 { return 0; }").expect("tokenize");
    let prog = crate::parse(tokens).expect("parse");
    let axle_ast::DeclarationKind::Function(fd) = &prog.declarations[0].kind else {
        panic!("expected a function declaration");
    };
    assert!(fd.is_inline);
}

#[test]
fn test_parse_plain_fn_is_not_inline() {
    let tokens = axle_lexer::tokenize("fn f() : i32 { return 0; }").expect("tokenize");
    let prog = crate::parse(tokens).expect("parse");
    let axle_ast::DeclarationKind::Function(fd) = &prog.declarations[0].kind else {
        panic!("expected a function declaration");
    };
    assert!(!fd.is_inline);
}

// ============================================================================
// `readonly` field modifier (replaces `final`) — parsed onto `is_readonly`
// ============================================================================

#[test]
fn test_parse_readonly_field_sets_flag() {
    let src = "class C { readonly x : i32, y : i32 }";
    let prog = crate::parse(axle_lexer::tokenize(src).expect("tokenize")).expect("parse");
    let axle_ast::DeclarationKind::Class(c) = &prog.declarations[0].kind else {
        panic!("expected a class declaration");
    };
    let fields: Vec<&axle_ast::StructField> = c
        .members
        .iter()
        .filter_map(|m| match m {
            axle_ast::ClassMember::Field(f) => Some(f),
            _ => None,
        })
        .collect();
    assert!(fields[0].is_readonly, "`readonly x` should set is_readonly");
    assert!(!fields[1].is_readonly, "plain `y` should not be readonly");
}
