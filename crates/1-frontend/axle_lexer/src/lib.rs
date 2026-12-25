//! Layer: L2 — front-end — source bytes to tokens, pure over the L1 structures.
//! Depends on: axle_diagnostics (L0).
//!
//! Entry: any text. Exit: its tokens, each with where it is written, or every
//! error of it. No input panics, and an error costs the bytes it names and
//! nothing around them ([`tokenize_recovering`]).
//!
//! | To know | Read |
//! |---|---|
//! | which words and symbols exist | the table of [`token`] |
//! | what a number, a string or a `char` holds | `literals` |
//! | why a text is refused, and the words of it | `refusal`, [`error`] |
//! | where the comments are | [`trivia`], [`doc_scan`] |
//! | which bracket closes which | [`brackets`] |

pub mod brackets;
pub mod doc_scan;
pub mod error;
pub mod keywords;
pub mod lexer;
mod literals;
mod refusal;
pub mod token;
mod token_display;
pub mod trivia;

pub use brackets::{innermost_open_before, matching_close, BracketFamily, BracketRefusal};
pub use doc_scan::{scan_doc_blocks, DocBlock};
pub use error::LexError;
pub use keywords::{is_identifier, KEYWORDS};
pub use lexer::{tokenize, tokenize_recovering, tokenize_with_source, SpannedToken};
pub use literals::escape::{escape_body, escape_string_body, Quote};
pub use literals::text::{Hole, Text, TextPart};
pub use token::Token;
pub use trivia::{tokenize_with_trivia, CommentForm, CommentSpan, Lexed};
