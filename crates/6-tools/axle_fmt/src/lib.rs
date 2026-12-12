//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_common (L0), axle_ast (L1), axle_lexer (L2), axle_parser (L2),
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
//! Comment fidelity: the parser stores no comments on the AST, so the lexer
//! reports their spans beside the tokens (`axle_lexer::tokenize_with_trivia`),
//! the `comments` module turns them into a cursor, and the lowering layer
//! re-emits each comment ahead of the nearest following item or statement
//! (leading / standalone granularity). A comment on the same line as code
//! travels with the entry it follows and is aligned into the block's comment
//! column — see the crate README.
//!
//! Two doors: [`format_source`] renders, and [`format_checked`] renders and
//! proves the result (same program, comments kept, a fixed point) before a
//! driver may write it.

pub(crate) mod comments;
pub mod config;
pub(crate) mod doc;
mod edits;
pub(crate) mod error;
mod files;
mod gate;
pub(crate) mod lower;

use std::cell::Cell;
use std::collections::HashMap;

use comments::Trivia;
use edits::line_ending::LineEnding;
use lower::{lower_program, LowerCtx, UnusableSpan};

pub use config::config_check;
pub use config::config_check::{config_for_file, Columns, FmtConfigError, IndentWidth};
pub use config::{config_for_project, FmtConfig, FmtOverrides, UseLayers, UseSort};
pub use edits::diff::{line_diff, render_plain, DiffLine, DiffLineKind};
pub use edits::edit::{EditScript, LineEdit};
pub use edits::{diff, edit, line_ending};
pub use error::FmtError;
pub use files::walk;
pub use files::walk::collect_axle_files;
pub use gate::budget::{BudgetExceeded, FormatBudget};
pub use gate::checked::{format_checked, Formatted, Outcome, Refusal};
pub use gate::identity::{verify_identity, IdentityDrift};
pub use gate::{budget, checked, identity};

/// Format `source` under `cfg`.
///
/// Tokenizes, parses, lowers the AST to a document, and renders it. A
/// formatted program always ends in a single newline. The text is what the
/// layout produced and is not proven: a driver that writes it takes it from
/// [`format_checked`], which also refuses a lowering that could not copy a
/// source range ([`Refusal::UnusableSpan`]).
///
/// # Errors
///
/// Returns every lexer error ([`FmtError::Lex`]) when the source does not
/// tokenize, or every parser error ([`FmtError::Parse`]) when it does not
/// parse. In both cases the input is returned unchanged by the caller —
/// the formatter does not edit source it cannot understand.
pub fn format_source(source: &str, cfg: &FmtConfig) -> Result<String, Vec<FmtError>> {
    render(source, cfg).map(|rendered| rendered.text)
}

/// What the layout produced, with the one fact the text alone cannot show.
pub(crate) struct Rendered {
    /// The formatted text.
    pub(crate) text: String,
    /// The first source range the lowering could not copy verbatim; when set,
    /// `text` is missing that range and must not be written.
    pub(crate) span_fault: Option<UnusableSpan>,
}

/// Lex, parse, lower and render `source`; the shared body of both doors.
pub(crate) fn render(source: &str, cfg: &FmtConfig) -> Result<Rendered, Vec<FmtError>> {
    let lexed = axle_lexer::tokenize_with_trivia(source)
        .map_err(|errs| errs.into_iter().map(FmtError::Lex).collect::<Vec<_>>())?;
    let trivia = Trivia::from_spans(source, &lexed.comments);
    let program = axle_parser::parse(lexed.tokens)
        .map_err(|errs| errs.into_iter().map(FmtError::Parse).collect::<Vec<_>>())?;

    let mut cx = LowerCtx {
        cfg,
        src: source,
        trivia,
        decl_field_cols: HashMap::new(),
        indent_cols: 0,
        in_interpolation: false,
        span_fault: Cell::new(None),
    };
    let document = lower_program(&mut cx, &program);
    Ok(Rendered {
        text: LineEnding::detect(source).apply(document.render(cfg)),
        span_fault: cx.span_fault.get(),
    })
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
