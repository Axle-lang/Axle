//! How a token reads in a diagnostic: as the source spells it, between
//! backquotes, and never by its variant name.

use std::fmt::{self, Display, Formatter};

use crate::literals::escape::escape_string_body;
use crate::token::Token;

impl Display for Token {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Token::Identifier(name) => write!(f, "`{name}`"),
            Token::IntLiteral(value) => write!(f, "`{value}`"),
            Token::FloatLiteral(value) => write!(f, "`{value}`"),
            Token::StringLiteral(text) => match text.plain() {
                Some(plain) => write!(f, "\"{}\"", escape_string_body(plain)),
                None => write!(f, "a string with a `${{…}}`"),
            },
            Token::CharLiteral(character) => write!(f, "'{}'", character.escape_default()),
            Token::DocComment(_) => write!(f, "a doc comment"),
            Token::Eof => write!(f, "end of input"),
            fixed => write!(f, "`{}`", fixed.spelling().unwrap_or_default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_display_a_value_shows_what_was_written() {
        let shown = [
            (Token::Identifier("count".into()), "`count`"),
            (Token::IntLiteral(42), "`42`"),
            (Token::FloatLiteral(1.5), "`1.5`"),
            (Token::StringLiteral("a\nb".into()), "\"a\\nb\""),
            (Token::CharLiteral('\n'), "'\\n'"),
            (Token::DocComment("text".into()), "a doc comment"),
            (Token::Eof, "end of input"),
        ];
        for (token, expected) in shown {
            assert_eq!(token.to_string(), expected);
        }
    }

    #[test]
    fn test_display_a_fixed_spelling_is_quoted_as_written() {
        assert_eq!(Token::SelfKw.to_string(), "`self`");
        assert_eq!(Token::TypeBoolean.to_string(), "`bool`");
        assert_eq!(Token::UShrAssign.to_string(), "`>>>=`");
    }
}
