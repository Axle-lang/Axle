//! A primitive type heading a member path: `i8::from(x)`, `u8::MAX`.
//!
//! The head is its own node, built only where a numeric type token or `char` is
//! followed by `::`; the member after it comes from the ordinary postfix loop.
//! A `.` after the type is refused with the `::` spelling.

use axle_ast::expression::{Expression, ExpressionKind, PrimitiveTypeName};
use axle_lexer::tokenize;

use crate::parser::Parser;

fn parse(source: &str) -> Result<Expression, String> {
    parse_refusal(source).map_err(|refusal| refusal.0)
}

/// The message and the hint of a refused source.
fn parse_refusal(source: &str) -> Result<Expression, (String, Option<String>)> {
    let tokens = tokenize(source).expect("the source lexes");
    Parser::new(tokens)
        .parse_expression()
        .map_err(|e| (e.message, e.hint))
}

#[test]
fn test_parse_primitive_type_dotted_call_is_refused_with_the_scoped_spelling() {
    let (message, hint) =
        parse_refusal("i8.from(200)").expect_err("a type's static is reached with `::`");
    assert!(message.contains("`i8.from`"), "{message}");
    assert!(hint.is_some_and(|h| h.contains("i8::from")));
}

#[test]
fn test_parse_primitive_type_dotted_bound_is_refused_with_the_scoped_spelling() {
    let (message, hint) =
        parse_refusal("u8.MAX").expect_err("a type's static is reached with `::`");
    assert!(message.contains("`u8.MAX`"), "{message}");
    assert!(hint.is_some_and(|h| h.contains("u8::MAX")));
}

#[test]
fn test_parse_char_type_heads_a_member_path() {
    let e = parse("char::from(98)").expect("a char conversion parses");
    assert!(matches!(e.kind, ExpressionKind::FunctionCall { .. }));
}

#[test]
fn test_parse_bool_type_with_a_member_is_still_refused() {
    let message = parse("bool.from(1)").expect_err("`bool` carries no members");
    assert!(message.contains("expression position"), "{message}");
}

#[test]
fn test_parse_primitive_type_scoped_call_heads_a_function_call() {
    let e = parse("i8::from(200)").expect("a `::` conversion call parses");
    let ExpressionKind::FunctionCall { callee, .. } = &e.kind else {
        panic!("expected a function call, got {:?}", e.kind);
    };
    let ExpressionKind::ScopedPath {
        namespace, name, ..
    } = &callee.kind
    else {
        panic!("expected a scoped path callee, got {:?}", callee.kind);
    };
    assert_eq!(name, "from");
    assert!(matches!(
        namespace.kind,
        ExpressionKind::PrimitiveType(PrimitiveTypeName::I8)
    ));
}

#[test]
fn test_parse_primitive_type_scoped_bound_heads_a_scoped_path() {
    let e = parse("u8::MAX").expect("a `::` bound parses");
    let ExpressionKind::ScopedPath {
        namespace, name, ..
    } = &e.kind
    else {
        panic!("expected a scoped path, got {:?}", e.kind);
    };
    assert_eq!(name, "MAX");
    assert!(matches!(
        namespace.kind,
        ExpressionKind::PrimitiveType(PrimitiveTypeName::U8)
    ));
}
