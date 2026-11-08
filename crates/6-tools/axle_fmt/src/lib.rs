//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_common (L1), axle_ast (L1), axle_lexer (L2), axle_parser (L2),
//! axle_project (L3).
//!
//! Axle source formatter.
//!
//!
//! Pipeline role: a configurable pretty-printer that sits beside the
//! compiler proper. It tokenizes and parses source exactly as the
//! front-end does, lowers the resulting AST to a Wadler/Prettier-style
//! `Doc` document, and renders that to text under an
//! [`FmtConfig`]. It never runs sema or codegen — formatting stops at the
//! parser.
//!
//! Entry invariant: a source string and a resolved [`FmtConfig`]. Exit
//! invariant: either the formatted source (whose every line is within the
//! configured width where breaks allow, with no trailing whitespace and a
//! single terminating newline) or a [`FmtError`] — the formatter refuses
//! to rewrite source it cannot lex or parse, so it can never silently
//! mangle a broken buffer.
//!
//! Comment fidelity: the lexer discards comments and the parser stores
//! none on the AST, so the `comments` module re-scans the raw source and the
//! lowering layer re-emits each comment ahead of the nearest following
//! item or statement (leading / standalone granularity). A comment on the
//! same line as code travels with the entry it follows and is aligned into
//! the block's comment column — see the crate README.

pub(crate) mod comments;
pub mod config;
pub mod diff;
pub(crate) mod doc;
pub(crate) mod error;
pub(crate) mod lower;
mod project;
mod source;

use std::collections::HashMap;

use comments::Trivia;
pub use config::{FmtConfig, FmtOverrides, UseLayers, UseSort};
pub use diff::{line_diff, render_plain, DiffLine, DiffLineKind};
pub use error::FmtError;
use lower::{lower_program, LowerCtx};
pub use project::config_for_project;

/// Format `source` under `cfg`.
///
/// Tokenizes, parses, lowers the AST to a document, and renders it. A
/// formatted program always ends in a single newline.
///
/// # Errors
///
/// Returns every lexer error ([`FmtError::Lex`]) when the source does not
/// tokenize, or every parser error ([`FmtError::Parse`]) when it does not
/// parse. In both cases the input is returned unchanged by the caller —
/// the formatter does not edit source it cannot understand.
pub fn format_source(source: &str, cfg: &FmtConfig) -> Result<String, Vec<FmtError>> {
    let tokens = axle_lexer::tokenize(source)
        .map_err(|errs| errs.into_iter().map(FmtError::Lex).collect::<Vec<_>>())?;
    let program = axle_parser::parse(tokens)
        .map_err(|errs| errs.into_iter().map(FmtError::Parse).collect::<Vec<_>>())?;

    let mut cx = LowerCtx {
        cfg,
        src: source,
        trivia: Trivia::scan(source),
        decl_field_cols: HashMap::new(),
        indent_cols: 0,
        in_interpolation: false,
    };
    let document = lower_program(&mut cx, &program);
    Ok(doc::layout(&document, cfg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format_source(src, &FmtConfig::default()).expect("format")
    }

    #[test]
    fn test_format_source_unparseable_returns_err() {
        // A stray `}` with no opening construct fails to parse — the
        // formatter must decline rather than emit mangled text.
        let result = format_source("fn f( {", &FmtConfig::default());
        assert!(result.is_err());
    }

    #[test]
    fn test_format_source_is_idempotent() {
        let src = "fn add(a : i32,b : i32):i32{return a+b;}\n";
        let once = fmt(src);
        let twice = fmt(&once);
        assert_eq!(once, twice, "formatting must be idempotent");
    }

    #[test]
    fn test_format_source_normalises_spacing() {
        let out = fmt("fn add(a : i32, b : i32) : i32 { return a + b; }\n");
        let expected = "fn add(a : i32, b : i32) : i32 {\n    return a + b;\n}\n";
        assert_eq!(out, expected);
    }
}
