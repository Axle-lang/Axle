//! `!is` is the negated type test only where a name does not go on: `!isnew` is
//! `!` before the name `isnew`, whatever `new` would mean alone.

use axle_diagnostics::SourceId;

use axle_lexer::{tokenize, tokenize_recovering, Token, KEYWORDS};

fn tokens_of(source: &str) -> Vec<Token> {
    let tokens = tokenize(source).unwrap_or_else(|errors| panic!("{source:?}: {errors:?}"));
    tokens.into_iter().map(|t| t.token).collect()
}

/// `!name` is what `! name` is.
#[track_caller]
fn assert_negated_name(name: &str) {
    assert_eq!(
        tokens_of(&format!("!{name}")),
        tokens_of(&format!("! {name}")),
        "{name}"
    );
}

#[test]
fn test_a_negated_name_that_goes_on_with_a_keyword_is_one_name() {
    for word in KEYWORDS {
        assert_negated_name(&format!("is{word}"));
    }
}

#[test]
fn test_a_negated_name_that_goes_on_with_a_digit_is_one_name() {
    for name in ["is8", "is3D", "is2x4", "is_", "is_8", "is__new"] {
        assert_negated_name(name);
    }
}

#[test]
fn test_the_operator_stands_before_anything_a_name_cannot_hold() {
    for after in [" T", "(T)", "\nT", "/* c */T", "", ".T", "\"text\""] {
        let tokens = tokens_of(&format!("x !is{after}"));
        assert_eq!(tokens[1], Token::NotIs, "{after:?}: {tokens:?}");
    }
}

#[test]
fn test_the_two_tokens_of_a_negated_name_cover_it_exactly() {
    const FILE: SourceId = SourceId(3);
    let source = "a = !isnew;";
    let (tokens, errors) = tokenize_recovering(source, FILE);
    assert!(errors.is_empty());
    let covered: Vec<&str> = tokens
        .iter()
        .map(|t| &source[t.span.start() as usize..t.span.end() as usize])
        .collect();
    assert_eq!(covered, ["a", "=", "!", "isnew", ";", ""]);
    assert!(tokens.iter().all(|t| t.span.source() == FILE));
}

/// Each `!is` restarts the reading where it stands, so a file full of them is
/// read once.
#[test]
fn test_many_negated_names_are_all_read() {
    const NAMES: usize = 20_000;
    let tokens = tokens_of(&"!is8 ".repeat(NAMES));
    assert_eq!(tokens.len(), 2 * NAMES + 1);
}
