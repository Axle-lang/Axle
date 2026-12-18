//! Comment recovery and re-emission.
//!
//! The lexer drops line and block comments and the parser stores none of them
//! on AST nodes, so the formatter would silently delete every comment if it
//! printed the AST alone. The lexer reports every comment span beside its
//! tokens (`axle_lexer::tokenize_with_trivia`); this family turns those spans
//! into a source-ordered cursor the lowering drains.
//!
//! Entry invariant: the verbatim source and the lexer's comment spans. Exit
//! invariant: a [`Trivia`] cursor whose comments are sorted by start offset;
//! lowering drains it in source order, so each comment is re-emitted exactly
//! once — ahead of the nearest following item or statement (leading), or after
//! the node it trails on the same line. The `// fmt: off` / `// fmt: on` /
//! `// fmt-ignore` directives are lifted into byte ranges the lowering slices
//! verbatim; the directives themselves stay ordinary comments.

mod comment;
mod cursor;
mod directives;
mod neighbourhood;

pub use comment::Comment;
pub use cursor::{ItemExtent, Trivia};
pub(crate) use neighbourhood::leading_block_start;
