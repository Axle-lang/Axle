#![allow(clippy::approx_constant)]
use axle_lexer::{tokenize, Token};

fn assert_lex(input: &str, expected_token: Token) {
    let tokens = tokenize(input).unwrap();
    assert_eq!(
        tokens[0].token, expected_token,
        "Input '{}' produced {:?}, expected {:?}",
        input, tokens[0].token, expected_token
    );
}

#[test]
fn test_decimal_integers() {
    assert_lex("42", Token::IntLiteral(42));
    assert_lex("0", Token::IntLiteral(0));
    assert_lex("999999", Token::IntLiteral(999999));
}

#[test]
fn test_decimal_with_underscores() {
    assert_lex("1_000_000", Token::IntLiteral(1000000));
    assert_lex("100_200_300", Token::IntLiteral(100200300));
    assert_lex("1_2_3", Token::IntLiteral(123));
}

#[test]
fn test_hexadecimal_integers() {
    assert_lex("0xFF", Token::IntLiteral(255));
    assert_lex("0x00", Token::IntLiteral(0));
    assert_lex("0x10", Token::IntLiteral(16));
    assert_lex("0xAB_CD", Token::IntLiteral(0xABCD));
    assert_lex("0xff", Token::IntLiteral(255));
}

#[test]
fn test_binary_integers() {
    assert_lex("0b1010", Token::IntLiteral(10));
    assert_lex("0b0000", Token::IntLiteral(0));
    assert_lex("0b1111_1111", Token::IntLiteral(255));
    assert_lex("0b10101010", Token::IntLiteral(170));
}

#[test]
fn test_octal_integers() {
    assert_lex("0o77", Token::IntLiteral(63));
    assert_lex("0o10", Token::IntLiteral(8));
    assert_lex("0o00", Token::IntLiteral(0));
    assert_lex("0o7_7", Token::IntLiteral(63));
}

#[test]
fn test_float_literals() {
    assert_lex("3.14", Token::FloatLiteral(3.14));
    assert_lex("0.0", Token::FloatLiteral(0.0));
    assert_lex("1.0", Token::FloatLiteral(1.0));
    assert_lex("999.999", Token::FloatLiteral(999.999));
}

#[test]
fn test_float_scientific_notation() {
    assert_lex("1.0e10", Token::FloatLiteral(1.0e10));
    assert_lex("2.5E-3", Token::FloatLiteral(2.5e-3));
    assert_lex("1.0e5", Token::FloatLiteral(1.0e5));
    assert_lex("1.0e+10", Token::FloatLiteral(1.0e10));
}

#[test]
fn test_float_with_underscores() {
    assert_lex("1_000.5", Token::FloatLiteral(1000.5));
    assert_lex("3.14_15", Token::FloatLiteral(3.1415));
}

#[test]
fn test_string_empty() {
    assert_lex(r#""""#, Token::StringLiteral("".to_string()));
}

#[test]
fn test_string_simple() {
    assert_lex(r#""hello""#, Token::StringLiteral("hello".to_string()));
    assert_lex(r#""world""#, Token::StringLiteral("world".to_string()));
}

#[test]
fn test_string_with_spaces() {
    assert_lex(
        r#""hello world""#,
        Token::StringLiteral("hello world".to_string()),
    );
}

#[test]
fn test_string_with_escape_newline() {
    assert_lex(
        r#""hello\nworld""#,
        Token::StringLiteral("hello\nworld".to_string()),
    );
}

#[test]
fn test_string_with_escape_tab() {
    assert_lex(
        r#""hello\tworld""#,
        Token::StringLiteral("hello\tworld".to_string()),
    );
}

#[test]
fn test_string_with_escape_quote() {
    assert_lex(
        r#""escaped \"quote\"""#,
        Token::StringLiteral("escaped \"quote\"".to_string()),
    );
}

#[test]
fn test_string_with_backslash() {
    assert_lex(
        r#""back\\slash""#,
        Token::StringLiteral("back\\slash".to_string()),
    );
}

#[test]
fn test_backtick_string_lexes_as_string_literal() {
    // A backtick template is the same token as a double-quoted string; the
    // `${…}` interpolation is resolved later, in the parser.
    assert_lex("`hello`", Token::StringLiteral("hello".to_string()));
}

#[test]
fn test_backtick_string_keeps_interpolation_marker_verbatim() {
    // The lexer does not resolve `${…}` — it hands the raw content to the
    // parser, exactly as it does for a double-quoted interpolation.
    assert_lex("`x=${a}`", Token::StringLiteral("x=${a}".to_string()));
}

#[test]
fn test_backtick_string_spans_newlines() {
    assert_lex(
        "`line1\nline2`",
        Token::StringLiteral("line1\nline2".to_string()),
    );
}

#[test]
fn test_char_simple() {
    assert_lex("'a'", Token::CharLiteral('a'));
    assert_lex("'z'", Token::CharLiteral('z'));
    assert_lex("'0'", Token::CharLiteral('0'));
}

#[test]
fn test_char_with_escape() {
    assert_lex("'\\n'", Token::CharLiteral('\n'));
    assert_lex("'\\t'", Token::CharLiteral('\t'));
    assert_lex("'\\r'", Token::CharLiteral('\r'));
    assert_lex("'\\\\'", Token::CharLiteral('\\'));
}

#[test]
fn test_char_unicode_escape_lexes_to_its_scalar() {
    assert_lex("'\\u{41}'", Token::CharLiteral('A'));
    assert_lex("'\\u{1F600}'", Token::CharLiteral('😀'));
}

#[test]
fn test_char_malformed_escape_is_a_lex_error() {
    assert!(tokenize("'\\q'").is_err(), "an undefined escape");
    assert!(tokenize("'\\u{110000}'").is_err(), "past the last scalar");
    assert!(tokenize("'\\u{D800}'").is_err(), "a surrogate");
    assert!(tokenize("'\\u{}'").is_err(), "empty braces");
}

#[test]
fn test_string_malformed_unicode_escape_is_a_lex_error() {
    assert!(tokenize("\"a\\u{110000}b\"").is_err());
    assert!(tokenize("\"\\u{}\"").is_err());
}

#[test]
fn test_negative_numbers_are_tokens() {
    // Note: -42 is a minus operator followed by an integer, not a single token
    let tokens = tokenize("-42").unwrap();
    assert_eq!(tokens[0].token, Token::Minus);
    assert_eq!(tokens[1].token, Token::IntLiteral(42));
}

/// The widest literal any Axle integer type can hold lexes, and one more does
/// not.
///
/// A literal has no type of its own, so the lexer's bound is the widest window
/// the language offers rather than the one an `i64` happens to have. Both ends
/// are asserted: without the first, `u64` has values no source can name; without
/// the second, the payload silently absorbs digits no type could accept.
#[test]
fn test_decimal_literal_spans_the_widest_integer_window() {
    let tokens = tokenize("18446744073709551615").unwrap();
    assert_eq!(tokens[0].token, Token::IntLiteral(u64::MAX as i128));
    assert!(
        tokenize("18446744073709551616").is_err(),
        "a literal past every integer window must be a lex error, never a \
         truncation and never a silent zero"
    );
}

/// Every radix carries the same width — the bound is the language's, not the
/// spelling's.
#[test]
fn test_every_radix_reaches_the_widest_integer_window() {
    for src in [
        "0xFFFFFFFFFFFFFFFF",
        "0o1777777777777777777777",
        "0b1111111111111111111111111111111111111111111111111111111111111111",
    ] {
        let tokens = tokenize(src).unwrap();
        assert_eq!(
            tokens[0].token,
            Token::IntLiteral(u64::MAX as i128),
            "{src} did not reach the widest window"
        );
    }
    assert!(tokenize("0x10000000000000000").is_err());
}

/// The boundary bit patterns: `i64::MAX` lexes as itself, and the value one
/// past it is a `u64`, not an error.
#[test]
fn test_a_literal_past_the_signed_window_is_no_longer_an_error() {
    let tokens = tokenize("9223372036854775807").unwrap();
    assert_eq!(tokens[0].token, Token::IntLiteral(i64::MAX as i128));
    let tokens = tokenize("9223372036854775808").unwrap();
    assert_eq!(tokens[0].token, Token::IntLiteral(i64::MAX as i128 + 1));
}
