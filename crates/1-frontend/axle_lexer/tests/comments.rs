//! Comments leave the token stream, and only what a comment covers leaves with
//! it. A `///` line stays, as a token of its own.

use axle_lexer::{tokenize, Token};

fn tokens(source: &str) -> Vec<Token> {
    let spanned = tokenize(source).unwrap_or_else(|errors| panic!("{source:?}: {errors:?}"));
    spanned.into_iter().map(|spanned| spanned.token).collect()
}

fn name(text: &str) -> Token {
    Token::Identifier(text.to_string())
}

fn doc(text: &str) -> Token {
    Token::DocComment(text.into())
}

#[test]
fn test_a_comment_leaves_the_tokens_around_it() {
    let sources = [
        "a // to the end of the line\nb",
        "a\n// a line of its own\nb",
        "a // `quote \" and /* opener\nb",
        "a /* inside a line */ b",
        "a/**/b",
        "a/***/b",
        "a /* one */ /* two */ b",
        "a /* over\n several\r\n * lines\n **/ b",
        "a /* `quote \" and // opener */ b",
        "a /** documentation **/ b",
        "a b // the end of the file",
        "a b /* the end of the file */",
    ];
    for source in sources {
        assert_eq!(
            tokens(source),
            [name("a"), name("b"), Token::Eof],
            "{source:?}"
        );
    }
}

/// The first `*/` closes the comment, whatever was opened inside it.
#[test]
fn test_a_block_comment_does_not_nest() {
    assert_eq!(
        tokens("/* outer /* inner */ a"),
        [name("a"), Token::Eof],
        "one opener is enough for one closer"
    );
    assert_eq!(
        tokens("/* outer /* inner */ a */"),
        [name("a"), Token::Star, Token::Slash, Token::Eof],
        "the second closer closes nothing"
    );
}

#[test]
fn test_a_documentation_line_is_a_token() {
    assert_eq!(
        tokens("/// First.\na\n    ///   Second.  \r\nb ///"),
        [
            doc("First."),
            name("a"),
            doc("Second."),
            name("b"),
            doc(""),
            Token::Eof
        ]
    );
}

#[test]
fn test_a_comment_inside_a_string_is_text() {
    for text in ["// no", "/* no */", "/// no", "/** no"] {
        for source in [format!("\"{text}\""), format!("`{text}`")] {
            let string = Token::StringLiteral(text.into());
            assert_eq!(tokens(&source), [string, Token::Eof], "{source}");
        }
    }
}
