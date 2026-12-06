//! Comment spans — the trivia the token stream drops.
//!
//! The token rules skip `//` and `/* */`, so a tool that must keep comments
//! (the formatter) cannot recover them from the tokens alone. Re-scanning the
//! raw bytes is a second lexer that disagrees with the first the moment a
//! string form it does not know (a backtick template holding `'` or `//`)
//! appears. This module reads the comments out of the one place the lexer
//! guarantees can only hold whitespace and comments: the gap between two
//! consecutive tokens. A `///` run is itself a token, so it is reported from
//! the token list.
//!
//! Entry: source text. Exit: the token stream and every comment span in source
//! order; a source that does not lex is refused with the lexer's own errors.

use axle_diagnostics::{SourceId, Span};

use crate::error::LexError;
use crate::lexer::{saturate_usize_to_u32, tokenize_recovering, SpannedToken};
use crate::token::Token;

const LINE_COMMENT_OPEN: &[u8; 2] = b"//";
const BLOCK_COMMENT_OPEN: &[u8; 2] = b"/*";
const BLOCK_COMMENT_CLOSE: &str = "*/";

/// How a comment was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentForm {
    /// `// …` to the end of the line.
    Line,
    /// `/* … */`, possibly over several lines.
    Block,
    /// `/// …` — the form the lexer keeps as a [`Token::DocComment`].
    Doc,
}

/// One comment: where it sits and how it was written. The text is the source
/// slice the span covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CommentSpan {
    /// Byte range of the whole comment, delimiters included.
    pub span: Span,
    /// How it was written.
    pub form: CommentForm,
}

/// A token stream together with its comments.
#[derive(Debug, Clone)]
pub struct Lexed {
    /// The tokens, ending with [`Token::Eof`], exactly as [`crate::tokenize`]
    /// returns them.
    pub tokens: Vec<SpannedToken>,
    /// Every comment, sorted by start offset.
    pub comments: Vec<CommentSpan>,
}

/// Tokenize `source` and report its comments beside the tokens.
///
/// # Errors
///
/// Every lexer error, as [`crate::tokenize`] would return them.
pub fn tokenize_with_trivia(source: &str) -> Result<Lexed, Vec<LexError>> {
    tokenize_with_trivia_in(source, SourceId::ANONYMOUS)
}

/// [`tokenize_with_trivia`] tagging every token and comment span with
/// `source_id`, so a caller holding a `SourceMap` resolves them to the file.
///
/// # Errors
///
/// Every lexer error, as [`crate::tokenize_with_source`] would return them.
pub fn tokenize_with_trivia_in(source: &str, source_id: SourceId) -> Result<Lexed, Vec<LexError>> {
    let (tokens, errors) = tokenize_recovering(source, source_id);
    if !errors.is_empty() {
        return Err(errors);
    }
    let comments = comment_spans(source, source_id, &tokens);
    Ok(Lexed { tokens, comments })
}

fn comment_spans(source: &str, source_id: SourceId, tokens: &[SpannedToken]) -> Vec<CommentSpan> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for token in tokens {
        let start = token.span.start() as usize;
        let end = token.span.end() as usize;
        if let Some(gap) = source.get(cursor..start) {
            scan_gap(gap, cursor, source_id, &mut out);
        }
        if matches!(token.token, Token::DocComment(_)) {
            out.push(CommentSpan {
                span: token.span,
                form: CommentForm::Doc,
            });
        }
        cursor = cursor.max(end);
    }
    out
}

/// Read the comments out of `gap`, which starts at byte `base` of the source
/// and holds nothing but whitespace and comments.
fn scan_gap(gap: &str, base: usize, source_id: SourceId, out: &mut Vec<CommentSpan>) {
    let bytes = gap.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let opener = bytes.get(i..i + 2);
        if opener == Some(LINE_COMMENT_OPEN.as_slice()) {
            let end = gap
                .get(i..)
                .and_then(|rest| rest.find('\n'))
                .map_or(bytes.len(), |p| i + p);
            out.push(comment(source_id, base, i, end, CommentForm::Line));
            i = end;
        } else if opener == Some(BLOCK_COMMENT_OPEN.as_slice()) {
            let end = gap
                .get(i + 2..)
                .and_then(|rest| rest.find(BLOCK_COMMENT_CLOSE))
                .map_or(bytes.len(), |p| i + 2 + p + BLOCK_COMMENT_CLOSE.len());
            out.push(comment(source_id, base, i, end, CommentForm::Block));
            i = end;
        } else {
            i += 1;
        }
    }
}

fn comment(
    source_id: SourceId,
    base: usize,
    start: usize,
    end: usize,
    form: CommentForm,
) -> CommentSpan {
    CommentSpan {
        span: Span::with_source(
            source_id,
            saturate_usize_to_u32(base + start),
            saturate_usize_to_u32(base + end),
        ),
        form,
    }
}
