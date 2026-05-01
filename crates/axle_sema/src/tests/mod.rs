//! Integration tests for the sema pipeline.
//!
//! Split by theme:
//! - [`core`] — happy paths + localized error paths across inference,
//!   type-checking, binary ops, scopes, calls, return types, control
//!   flow, mutability, declarations, globals, variadics, strings,
//!   arrays, nested declarations, imports, error messages.
//! - [`error_cases`] — "intentional error" programs where the assertion
//!   is `result.is_err()`. Reading this file tells you what sema
//!   actively rejects.
//! - [`invariants`] — structural invariants on the typed program
//!   (every `Expression.resolved_type` is populated, span collisions
//!   don't leak, …). Regression tests for BUG-S1.

use crate::{analyze_with_opts, AnalyzeOptions, HirProgram, SemanticResult};
use axle_lexer::tokenize;
use axle_parser::parse;

pub(super) fn analyze_code(source: &str) -> SemanticResult<HirProgram> {
    let tokens = tokenize(source).map_err(|_| vec![])?;
    let program = parse(tokens).map_err(|_| vec![])?;
    analyze_with_opts(&program, AnalyzeOptions::for_user())
}

mod core;
mod error_cases;
mod invariants;
