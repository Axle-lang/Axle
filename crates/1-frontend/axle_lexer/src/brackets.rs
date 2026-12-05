//! Bracket matching over a token slice: the one answer to "where does this
//! `(` close" and "which `(` is still open here".
//!
//! Working over tokens rather than text means a bracket inside a string, a char
//! literal or a comment is never seen, which a byte scan has to rediscover with
//! its own quote and comment tracking. Three families (`()`, `[]`, `{}`) are
//! kept apart, so a closer only ever closes an opener of its own family.
//!
//! Entry: any token slice, well-formed or not (the recovering lexer hands over
//! half-typed code). Exit: an index into that slice, or a refusal that is a
//! value. Nothing here panics or reads past the slice.

use crate::{SpannedToken, Token};

/// The three bracket families, kept apart so a closer of one never closes an
/// opener of another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BracketFamily {
    /// `(` and `)`.
    Paren,
    /// `[` and `]`.
    Square,
    /// `{` and `}`.
    Curly,
}

impl BracketFamily {
    /// The family `token` opens, or `None` when it is not an opening bracket.
    pub fn opened_by(token: &Token) -> Option<Self> {
        match token {
            Token::LParen => Some(Self::Paren),
            Token::LBracket => Some(Self::Square),
            Token::LBrace => Some(Self::Curly),
            _ => None,
        }
    }

    /// The family `token` closes, or `None` when it is not a closing bracket.
    pub fn closed_by(token: &Token) -> Option<Self> {
        match token {
            Token::RParen => Some(Self::Paren),
            Token::RBracket => Some(Self::Square),
            Token::RBrace => Some(Self::Curly),
            _ => None,
        }
    }
}

/// Why [`matching_close`] could not name a closer. Every variant carries the
/// token index the answer turned on, so a caller can point at it.
#[must_use = "a refusal says the bracket has no usable closer"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BracketRefusal {
    /// `open_index` lies outside the slice.
    OutOfRange {
        /// The index that was asked for.
        at: usize,
    },
    /// The token at `open_index` is not an opening bracket.
    NotAnOpener {
        /// The index that was asked for.
        at: usize,
    },
    /// The slice ends while the opener at `opener` is still open.
    Unclosed {
        /// The index of the opener left open.
        opener: usize,
    },
    /// A closer of another family met an open bracket: the nesting is broken.
    Mismatched {
        /// The index of the offending closer.
        at: usize,
    },
}

/// Index of the token that closes the opening bracket at `open_index`.
///
/// A closer of another family than the innermost open bracket is refused
/// ([`BracketRefusal::Mismatched`]) rather than skipped: asking where a bracket
/// closes in a stream whose nesting is already broken has no honest answer.
#[must_use = "the refusal says why no closer was found"]
pub fn matching_close(tokens: &[SpannedToken], open_index: usize) -> Result<usize, BracketRefusal> {
    let Some(opener) = tokens.get(open_index) else {
        return Err(BracketRefusal::OutOfRange { at: open_index });
    };
    let Some(family) = BracketFamily::opened_by(&opener.token) else {
        return Err(BracketRefusal::NotAnOpener { at: open_index });
    };

    let mut open: Vec<BracketFamily> = vec![family];
    for (index, spanned) in tokens.iter().enumerate().skip(open_index + 1) {
        if let Some(opened) = BracketFamily::opened_by(&spanned.token) {
            open.push(opened);
            continue;
        }
        let Some(closed) = BracketFamily::closed_by(&spanned.token) else {
            continue;
        };
        if open.last() != Some(&closed) {
            return Err(BracketRefusal::Mismatched { at: index });
        }
        open.pop();
        if open.is_empty() {
            return Ok(index);
        }
    }
    Err(BracketRefusal::Unclosed { opener: open_index })
}

/// Index of the innermost `kind` bracket still open just before `index`: the
/// topmost unmatched opener of that family among `tokens[..index]`, looking past
/// an inner unmatched bracket of another family (an array literal or a block
/// inside a call's arguments). `None` when no such bracket encloses `index`; an
/// `index` past the end reads the whole slice.
///
/// A closer of another family than the innermost open bracket is stray and
/// leaves the stack alone, because the question is asked of half-typed code
/// where an unbalanced closer is the normal case.
pub fn innermost_open_before(
    tokens: &[SpannedToken],
    index: usize,
    kind: BracketFamily,
) -> Option<usize> {
    let mut open: Vec<(BracketFamily, usize)> = Vec::new();
    for (position, spanned) in tokens.iter().enumerate().take(index) {
        if let Some(opened) = BracketFamily::opened_by(&spanned.token) {
            open.push((opened, position));
            continue;
        }
        let Some(closed) = BracketFamily::closed_by(&spanned.token) else {
            continue;
        };
        if open.last().is_some_and(|(family, _)| *family == closed) {
            open.pop();
        }
    }
    open.iter()
        .rev()
        .find(|(family, _)| *family == kind)
        .map(|(_, position)| *position)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;

    use super::*;
    use crate::tokenize_recovering;

    fn lex(text: &str) -> Vec<SpannedToken> {
        tokenize_recovering(text, SourceId::ANONYMOUS).0
    }

    /// Index of the first token that is `needle`.
    fn index_of(tokens: &[SpannedToken], needle: Token) -> usize {
        tokens
            .iter()
            .position(|spanned| spanned.token == needle)
            .expect("the fixture contains the token")
    }

    #[test]
    fn test_matching_close_skips_nested_brackets_of_every_family() {
        let tokens = lex("f(a[1], {b}, (c))");
        let open = index_of(&tokens, Token::LParen);
        let close = matching_close(&tokens, open).expect("a balanced call");
        assert_eq!(tokens[close].token, Token::RParen);
        assert_eq!(tokens[close].span.end() as usize, "f(a[1], {b}, (c))".len());
    }

    #[test]
    fn test_matching_close_ignores_a_bracket_inside_a_string() {
        let tokens = lex("f(\")\")");
        let open = index_of(&tokens, Token::LParen);
        let close = matching_close(&tokens, open).expect("the string hides its paren");
        assert_eq!(tokens[close].span.end() as usize, "f(\")\")".len());
    }

    #[test]
    fn test_matching_close_refuses_an_unclosed_bracket() {
        let tokens = lex("f(a, ");
        let open = index_of(&tokens, Token::LParen);
        assert_eq!(
            matching_close(&tokens, open),
            Err(BracketRefusal::Unclosed { opener: open })
        );
    }

    #[test]
    fn test_matching_close_refuses_a_closer_of_another_family() {
        let tokens = lex("f(a]");
        let open = index_of(&tokens, Token::LParen);
        let stray = index_of(&tokens, Token::RBracket);
        assert_eq!(
            matching_close(&tokens, open),
            Err(BracketRefusal::Mismatched { at: stray })
        );
    }

    #[test]
    fn test_matching_close_refuses_a_non_opener_and_an_index_past_the_end() {
        let tokens = lex("f(a)");
        assert_eq!(
            matching_close(&tokens, 0),
            Err(BracketRefusal::NotAnOpener { at: 0 })
        );
        let past = tokens.len() + 3;
        assert_eq!(
            matching_close(&tokens, past),
            Err(BracketRefusal::OutOfRange { at: past })
        );
    }

    #[test]
    fn test_innermost_open_before_finds_the_enclosing_paren() {
        let tokens = lex("f(a, g(b), c");
        let cursor = tokens.len();
        let found = innermost_open_before(&tokens, cursor, BracketFamily::Paren)
            .expect("the call is still open");
        assert_eq!(tokens[found].span.start(), 1);
    }

    #[test]
    fn test_innermost_open_before_looks_past_an_inner_other_family() {
        let tokens = lex("f(a, [1, {");
        let found = innermost_open_before(&tokens, tokens.len(), BracketFamily::Paren)
            .expect("the paren is open under the array and block");
        assert_eq!(tokens[found].span.start(), 1);
    }

    #[test]
    fn test_innermost_open_before_is_none_once_the_call_closed() {
        let tokens = lex("f(a) + 1");
        assert_eq!(
            innermost_open_before(&tokens, tokens.len(), BracketFamily::Paren),
            None
        );
    }

    #[test]
    fn test_innermost_open_before_ignores_a_stray_closer_of_another_family() {
        let tokens = lex("f(a]");
        let found = innermost_open_before(&tokens, tokens.len(), BracketFamily::Paren);
        assert!(found.is_some(), "a stray `]` closes nothing");
    }

    #[test]
    fn test_innermost_open_before_stops_at_the_index() {
        let tokens = lex("f(a)");
        assert_eq!(
            innermost_open_before(&tokens, 1, BracketFamily::Paren),
            None
        );
        assert_eq!(
            innermost_open_before(&tokens, 2, BracketFamily::Paren),
            Some(1)
        );
    }
}
