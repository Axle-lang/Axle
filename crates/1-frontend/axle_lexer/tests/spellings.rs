//! Every spelling the token rules declare is known to the tables that mirror
//! them: the keyword list tooling reads, and the text a diagnostic quotes.
//!
//! The spellings are read out of `token.rs` itself, so a token added there is
//! held here without a second list to update.

use std::collections::BTreeSet;

use axle_lexer::{is_identifier, tokenize, Token, KEYWORDS};

/// The source of the token rules.
const TOKEN_RULES: &str = include_str!("../src/token.rs");

/// What opens the table of the fixed spellings.
const TABLE: &str = "token_rules! {";

/// The spelling of every `"…" => Variant,` row of the table, read line by line:
/// a checkout may end them in CRLF.
fn declared_spellings() -> BTreeSet<&'static str> {
    let spellings: BTreeSet<&str> = TOKEN_RULES
        .lines()
        .skip_while(|line| *line != TABLE)
        .take_while(|line| *line != "}")
        .filter_map(|line| line.trim_start().strip_prefix('"'))
        .filter_map(|row| row.split_once("\" => "))
        .map(|(spelling, _)| spelling)
        .collect();
    assert!(spellings.contains("fn"), "the rules were not read");
    assert!(spellings.contains(">>>="), "the rules were not read");
    spellings
}

/// The one token `source` lexes to.
fn only_token(source: &str) -> Token {
    let tokens = tokenize(source).unwrap_or_else(|errors| panic!("`{source}`: {errors:?}"));
    match tokens.as_slice() {
        [token, end] if end.token == Token::Eof => token.token.clone(),
        other => panic!("`{source}` is one token, got {other:?}"),
    }
}

#[test]
fn test_keywords_are_exactly_the_words_the_rules_reserve() {
    let reserved: BTreeSet<&str> = declared_spellings()
        .into_iter()
        .filter(|spelling| is_identifier(spelling))
        .collect();
    let listed: BTreeSet<&str> = KEYWORDS.iter().copied().collect();
    assert_eq!(listed, reserved);
}

#[test]
fn test_every_fixed_spelling_is_one_token_that_displays_as_written() {
    for spelling in declared_spellings() {
        assert_eq!(only_token(spelling).to_string(), format!("`{spelling}`"));
    }
}

/// A reserved word is reserved whole: a longer name that starts or ends with it
/// stays a name.
#[test]
fn test_a_name_built_around_a_keyword_is_an_identifier() {
    for word in KEYWORDS {
        for name in [
            format!("{word}_"),
            format!("_{word}"),
            format!("{word}Name"),
        ] {
            assert_eq!(only_token(&name), Token::Identifier(name.clone()));
        }
    }
}

/// Keywords are written in lower case: another case is a name.
#[test]
fn test_a_keyword_in_upper_case_is_an_identifier() {
    for word in KEYWORDS {
        let name = word.to_uppercase();
        assert_eq!(only_token(&name), Token::Identifier(name.clone()));
    }
}
