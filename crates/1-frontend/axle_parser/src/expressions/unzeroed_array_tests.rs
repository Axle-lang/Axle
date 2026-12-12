//! `new unzeroed T[n]`: a modifier that is a word only where a type and a
//! `[count]` follow it.
//!
//! The word is not reserved, so the guard is the half that keeps `new unzeroed(…)`
//! (a class of that name) and `new unzeroed[n]` (an array of it) ordinary; the
//! shape tests hold the form itself.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_common::DataInit;
use axle_lexer::tokenize;

use crate::parser::Parser;

fn parse(source: &str) -> Expression {
    let tokens = tokenize(source).expect("the source lexes");
    Parser::new(tokens)
        .parse_expression()
        .unwrap_or_else(|e| panic!("`{source}` must parse, got {e:?}"))
}

fn data_init_of(source: &str) -> DataInit {
    match parse(source).kind {
        ExpressionKind::NewArray { data_init, .. } => data_init,
        other => panic!("`{source}` must be an array allocation, got {other:?}"),
    }
}

#[test]
fn test_parse_new_array_is_zeroed_by_default() {
    assert_eq!(data_init_of("new i32[4]"), DataInit::Zeroed);
}

#[test]
fn test_parse_new_unzeroed_array_records_the_data_init() {
    assert_eq!(data_init_of("new unzeroed i32[4]"), DataInit::Unzeroed);
}

#[test]
fn test_parse_new_unzeroed_array_of_a_generic_element() {
    assert_eq!(data_init_of("new unzeroed T[n + 1]"), DataInit::Unzeroed);
}

#[test]
fn test_parse_unzeroed_as_a_class_name_is_still_a_construction() {
    assert!(matches!(
        parse("new unzeroed(1)").kind,
        ExpressionKind::New { .. }
    ));
}

#[test]
fn test_parse_unzeroed_as_an_element_type_is_still_an_array_of_it() {
    assert_eq!(data_init_of("new unzeroed[4]"), DataInit::Zeroed);
}

#[test]
fn test_parse_new_unzeroed_without_a_count_is_refused_with_a_hint() {
    let source = "new unzeroed Point(1)";
    let tokens = tokenize(source).expect("the source lexes");
    let error = Parser::new(tokens)
        .parse_expression()
        .expect_err("an object is always constructed");
    assert!(error.message.contains("`unzeroed`"), "{}", error.message);
    assert!(error.is_signposted());
    // The caret sits on the word the message names, not on the class after it.
    let word = u32::try_from(source.find("unzeroed").expect("the word is there")).expect("short");
    assert_eq!(error.span.start(), word);
}
