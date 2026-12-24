//! What stands between two quotes: a string, or one character.

use logos::Lexer;

use crate::literals::escape::{self, Quote};
use crate::refusal::{Reason, Refusal};
use crate::token::Token;

/// How many bytes a quote takes, on either side.
const QUOTE_LEN: usize = 1;

/// The text of a string literal.
pub fn text(lexer: &mut Lexer<Token>, quote: Quote) -> Result<String, Refusal> {
    decode(lexer, quote)
}

/// The one character of a `char` literal.
pub fn character(lexer: &mut Lexer<Token>) -> Result<char, Refusal> {
    let text = decode(lexer, Quote::Single)?;
    let mut characters = text.chars();
    match (characters.next(), characters.next()) {
        (Some(character), None) => Ok(character),
        (None, _) => Err(Reason::EmptyChar.into()),
        (Some(_), Some(_)) => Err(Reason::SeveralCharacters.into()),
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

fn decode(lexer: &Lexer<Token>, quote: Quote) -> Result<String, Refusal> {
    let literal = lexer.slice();
    let body = &literal[QUOTE_LEN..literal.len() - QUOTE_LEN];
    escape::decode(body, quote).map_err(|refusal| refusal.moved_by(lexer.span().start + QUOTE_LEN))
}
