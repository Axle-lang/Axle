//! The literals: the places where a token means something other than the bytes
//! it is written with.
//!
//! Each function here is what a token rule calls on the text it matched. It
//! answers the value, or a [`Refusal`](crate::refusal::Refusal) that says why
//! there is none and on which bytes.

pub mod escape;
pub mod number;
pub mod quoted;
pub mod text;

use logos::Lexer;

use crate::token::Token;
use crate::trivia::{CommentForm, Comments};

/// What opens a documentation line.
const DOC_COMMENT_OPEN: &str = "///";

/// The text of a `/// …` line.
pub fn doc_comment(lexer: &mut Lexer<Token>) -> String {
    Comments::meet(lexer, CommentForm::Doc);
    let line = lexer.slice();
    let text = line.strip_prefix(DOC_COMMENT_OPEN).unwrap_or(line);
    text.trim().to_string()
}
