//! Layer: L2 — front-end — source bytes to tokens, pure over the L1 structures.
//! Depends on: axle_diagnostics (L0).
//!
//! Axle Lexer — Tokenizer for the Axle Programming Language
//!
//! This crate provides lexical analysis (tokenization) for Axle source code.
//! It supports 80+ keywords, operators, literals, and generates spanned tokens
//! with position information for error reporting.
//!
//! # Features
//!
//! - **80+ tokens**: Keywords, operators, literals, identifiers
//! - **Literal support**: Integers (dec, hex, bin, oct), floats, strings, chars
//! - **Position tracking**: Byte offsets for accurate error messages
//! - **Comment handling**: Line and block comments (skipped), doc comments (kept)
//! - **Error recovery**: Collects all errors instead of failing fast
//!
//! # Example
//!
//! ```ignore
//! use axle_lexer::tokenize;
//!
//! let source = "fn main() : i32 { return 42; }";
//! let tokens = tokenize(source)?;
//!
//! for token in tokens {
//!     println!("{}", token);
//! }
//! ```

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
pub use doc_scan::{clean_block_doc, scan_doc_blocks, scan_line_doc_blocks, DocBlock};
pub use error::LexError;
pub use keywords::{is_identifier, KEYWORDS};
pub use lexer::{tokenize, tokenize_recovering, tokenize_with_source, SpannedToken};
pub use literals::escape::{escape_body, escape_string_body, Quote};
pub use literals::text::{Hole, Text, TextPart};
pub use token::Token;
pub use trivia::{tokenize_with_trivia, tokenize_with_trivia_in, CommentForm, CommentSpan, Lexed};
