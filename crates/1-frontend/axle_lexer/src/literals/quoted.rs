//! What stands between two quotes: a string, or one character.

use logos::Lexer;

use crate::literals::escape::{Escape, Quote, BACKSLASH};
use crate::literals::text::{Text, TextReader};
use crate::refusal::{Reason, Refusal};
use crate::token::Token;

/// How many bytes a quote takes, on either side.
pub(super) const QUOTE_LEN: usize = 1;

/// The text of a string, and its holes.
pub fn text(lexer: &mut Lexer<Token>, quote: Quote) -> Result<Text, Refusal> {
    TextReader::new(body(lexer), quote)
        .read()
        .map_err(|refusal| in_the_source(refusal, lexer))
}

/// The one character of a `char`.
pub fn character(lexer: &mut Lexer<Token>) -> Result<char, Refusal> {
    let body = body(lexer);
    let first = body.chars().next().ok_or(Reason::EmptyChar)?;
    let (character, len) = match first {
        BACKSLASH => {
            let escape = Escape::read(body, Quote::Single)
                .map_err(|refusal| in_the_source(refusal, lexer))?;
            (escape.character, escape.len)
        }
        _ => (first, first.len_utf8()),
    };
    match len == body.len() {
        true => Ok(character),
        false => Err(Reason::SeveralCharacters.into()),
    }
}

/// A string or a `char` whose line ends before its closing quote.
pub fn unclosed_on_its_line<T>(_: &mut Lexer<Token>) -> Result<T, Refusal> {
    Err(Reason::UnclosedQuote.into())
}

/// A backtick string that nothing closes. Everything after it would be its
/// text, so the reading ends there and the error stays on the opener.
pub fn unclosed_template<T>(lexer: &mut Lexer<Token>) -> Result<T, Refusal> {
    Err(Refusal::of_an_opener(lexer, Reason::UnclosedTemplate))
}

/// What is written between the quotes of the literal `lexer` matched.
fn body<'a>(lexer: &Lexer<'a, Token>) -> &'a str {
    let literal = lexer.slice();
    &literal[QUOTE_LEN..literal.len() - QUOTE_LEN]
}

/// A refusal placed from the start of the body, placed from that of the source.
fn in_the_source(refusal: Refusal, lexer: &Lexer<Token>) -> Refusal {
    refusal.moved_by(lexer.span().start + QUOTE_LEN)
}
