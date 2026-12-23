//! **E0510** — a `Future<T>` handle consumed twice.
//!
//! A handle is one-shot: the runtime drains its slot on the first consumption
//! (`await f`, `f.timeout(ms)`, `Future::all(fs)`), and a second one reads
//! through an entry already released. The verdict is **must** — a second
//! consumption is reported only when every path reaching it drained the handle.
//!
//! The walk is the shared mechanism
//! [`crate::hir_analyses::shared::handle_flow`]; this module runs it over every
//! user function and reports what it finds.

#[cfg(test)]
mod tests;

use axle_hir::program::HirProgram;

use crate::error::SemanticError;
use crate::hir_analyses::shared::handle_flow;
use crate::hir_checks::harness;

/// Run the double-consumption check on every user function in `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let summaries = handle_flow::param_summaries(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        handle_flow::check_function(&summaries, f, errors);
    });
}
