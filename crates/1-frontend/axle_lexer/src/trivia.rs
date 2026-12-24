//! Comments: what the token stream leaves out and a formatter has to keep.
//!
//! The rules that match a comment note it down as they do ([`Comments`]), so
//! there is one reading of a source and nobody looks for comments in the text
//! again: a second reading disagrees with the first as soon as a string holds
//! `//` or a quote.

use logos::Lexer;

use axle_diagnostics::{SourceId, Span};

use crate::error::LexError;
use crate::lexer::{lex, span_offset, SpannedToken};
use crate::token::Token;

/// How a comment was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentForm {
    /// `// …` to the end of the line.
    Line,
    /// `/* … */`, possibly over several lines.
    Block,
    /// `/// …`, which is a [`Token::DocComment`] as well.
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
    /// Every comment, in source order.
    pub comments: Vec<CommentSpan>,
}

/// Tokenize `source` and report its comments beside the tokens.
///
/// # Errors
///
/// Every lexer error, as [`crate::tokenize`] would return them.
pub fn tokenize_with_trivia(source: &str) -> Result<Lexed, Vec<LexError>> {
    let (lexed, errors) = lex(source, SourceId::ANONYMOUS);
    match errors.is_empty() {
        true => Ok(lexed),
        false => Err(errors),
    }
}

/// The comments met so far; what the lexer carries from one token to the next.
#[derive(Debug)]
pub struct Comments {
    source: SourceId,
    met: Vec<CommentSpan>,
}

impl Comments {
    /// No comment yet, in the file `source`.
    pub(crate) fn none_in(source: SourceId) -> Self {
        Self {
            source,
            met: Vec::new(),
        }
    }

    pub(crate) fn into_spans(self) -> Vec<CommentSpan> {
        self.met
    }

    /// Note down what `lexer` just matched, a comment.
    pub(crate) fn meet(lexer: &mut Lexer<Token>, form: CommentForm) {
        let at = lexer.span();
        let source = lexer.extras.source;
        lexer.extras.met.push(CommentSpan {
            span: Span::with_source(source, span_offset(at.start), span_offset(at.end)),
            form,
        });
    }
}
