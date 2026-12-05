//! The identifier token under a cursor — the one door that turns a byte
//! offset into a *name* for the navigation handlers that rewrite or follow it.
//!
//! The HIR span index answers "which expression encloses this offset", which is
//! also true of a comment inside a call and of a word inside a string literal.
//! A handler that renames from the enclosing expression therefore renames a
//! symbol the cursor never touched. This door lexes the text and refuses unless
//! the offset sits on (or directly after) an identifier token, so comments,
//! string literals, keywords and punctuation can never become a symbol.
//!
//! Entry: the document text, its [`SourceId`] and a byte offset. Exit: the
//! identifier's span and spelling, or a typed refusal.

use axle_diagnostics::{SourceId, Span};
use axle_lexer::{tokenize_recovering, Token};

/// An identifier token and where it sits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentifierAt {
    /// Byte span of the identifier, tagged with the source it was lexed from.
    pub span: Span,
    /// The identifier's spelling.
    pub name: String,
}

/// Why an offset names no identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorRefusal {
    /// No token covers the offset: it lies in a comment, in whitespace, or past
    /// the end of the text.
    NoToken,
    /// A token covers the offset but spells no identifier: a string or number
    /// literal, a keyword, an operator.
    NotAnIdentifier,
}

impl IdentifierAt {
    /// The identifier covering `offset`, or the one ending exactly at it (the
    /// cursor sits right after the last character, where editors report it).
    ///
    /// The recovering lexer keeps the tokens around a lexical error, so a
    /// half-typed neighbour does not blank the answer.
    #[must_use = "a refusal means the cursor is not on a name"]
    pub fn locate(text: &str, source: SourceId, offset: u32) -> Result<Self, CursorRefusal> {
        let (tokens, _lex_errors) = tokenize_recovering(text, source);
        let covering = tokens.iter().find(|t| t.span.contains(source, offset));
        if let Some(token) = covering {
            if let Token::Identifier(name) = &token.token {
                return Ok(Self {
                    span: token.span,
                    name: name.clone(),
                });
            }
        }
        let adjacent = tokens
            .iter()
            .find(|t| t.span.end() == offset && matches!(t.token, Token::Identifier(_)));
        match (adjacent, covering) {
            (Some(token), _) => match &token.token {
                Token::Identifier(name) => Ok(Self {
                    span: token.span,
                    name: name.clone(),
                }),
                _ => Err(CursorRefusal::NotAnIdentifier),
            },
            (None, Some(_)) => Err(CursorRefusal::NotAnIdentifier),
            (None, None) => Err(CursorRefusal::NoToken),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "let k = 1; // note\nlet s = \"Point\";\n/* block */\n";

    fn offset_of(needle: &str) -> u32 {
        SOURCE.find(needle).expect("needle in fixture") as u32
    }

    #[test]
    fn test_locate_identifier_returns_name_and_span() {
        let found = IdentifierAt::locate(SOURCE, SourceId::ANONYMOUS, offset_of("k =")).expect("k");
        assert_eq!(found.name, "k");
        assert_eq!(found.span.start(), offset_of("k ="));
    }

    #[test]
    fn test_locate_cursor_right_after_identifier_still_names_it() {
        let after = offset_of("k =") + 1;
        let found = IdentifierAt::locate(SOURCE, SourceId::ANONYMOUS, after).expect("k");
        assert_eq!(found.name, "k");
    }

    #[test]
    fn test_locate_comment_is_refused_as_no_token() {
        let result = IdentifierAt::locate(SOURCE, SourceId::ANONYMOUS, offset_of("note"));
        assert_eq!(result, Err(CursorRefusal::NoToken));
        let block = IdentifierAt::locate(SOURCE, SourceId::ANONYMOUS, offset_of("block"));
        assert_eq!(block, Err(CursorRefusal::NoToken));
    }

    #[test]
    fn test_locate_word_inside_string_is_refused_as_not_an_identifier() {
        let result = IdentifierAt::locate(SOURCE, SourceId::ANONYMOUS, offset_of("Point") + 1);
        assert_eq!(result, Err(CursorRefusal::NotAnIdentifier));
    }

    #[test]
    fn test_locate_keyword_is_refused_as_not_an_identifier() {
        let result = IdentifierAt::locate(SOURCE, SourceId::ANONYMOUS, 1);
        assert_eq!(result, Err(CursorRefusal::NotAnIdentifier));
    }
}
