//! Whether the cursor sits inside a comment, read from the lexer.
//!
//! The lexer is the one authority on where a comment starts and ends: a
//! `/* … */` block can span lines, a `//` inside a string is not a comment,
//! and a `///` run is a token of its own. Asking it replaces a per-line text
//! scan that knew only `//` and so offered member completion inside the
//! prose of a block doc comment.
//!
//! Entry: the document rope and a byte offset. Exit: a verdict. A buffer the
//! lexer refuses (a stray character, an unterminated string) carries no
//! trustworthy comment spans, so the verdict then falls back to the line-local
//! `//` check the caller supplies.

use ropey::Rope;

use axle_lexer::{tokenize_with_trivia, CommentForm, CommentSpan};

/// `true` when `offset` lies inside a comment of the buffer `rope` holds.
/// `line_prefix_is_comment` answers for the cursor's line when the buffer
/// does not lex.
pub(super) fn in_comment(
    rope: &Rope,
    offset: u32,
    line_prefix_is_comment: impl FnOnce() -> bool,
) -> bool {
    let text = rope.to_string();
    match tokenize_with_trivia(&text) {
        Ok(lexed) => lexed
            .comments
            .iter()
            .any(|comment| holds_cursor(comment, offset)),
        Err(_) => line_prefix_is_comment(),
    }
}

/// A line comment holds the cursor through the end of its line (the caret
/// after the last character is still typing inside it); a block comment stops
/// holding it once `*/` is behind the caret.
fn holds_cursor(comment: &CommentSpan, offset: u32) -> bool {
    let (start, end) = (comment.span.start(), comment.span.end());
    match comment.form {
        CommentForm::Line | CommentForm::Doc => start < offset && offset <= end,
        CommentForm::Block => start < offset && offset < end,
    }
}
