#![doc = "Axle Lexer — Tokenizer for the Axle Programming Language"]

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
//! let source = "function main() { return 42; }";
//! let tokens = tokenize(source)?;
//!
//! for token in tokens {
//!     println!("{}", token);
//! }
//! ```

pub mod lexer;
mod literals;
pub mod token;

pub use lexer::{offset_to_line_col, tokenize, LexError, Span, SpannedToken};
pub use token::Token;
