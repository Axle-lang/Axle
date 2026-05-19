//! E0001 — program contains no top-level `main` function.
//!
//! The CLI compiles every `.axle` source as an executable today.
//! Without a top-level `fn main(): i32` (or `void`), the linker
//! fails late with an undefined-symbol error that gives users no
//! line / hint. Surface the missing entry point at sema time
//! instead, with a span anchored at the start of the source so
//! the diagnostic renderer still highlights *something* even when
//! the program is otherwise empty.

use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{HirFunctionKind, HirProgram, HirType};

/// Returns `true` when `f` is a free function named `main` with
/// the executable-entry shape (no parameters, returns `i32` or
/// `void`/`Unit`).
fn is_main_entry(f: &axle_hir::HirFunction) -> bool {
    if !matches!(f.kind, HirFunctionKind::Free) {
        return false;
    }
    if f.is_native || f.name != "main" || !f.params.is_empty() {
        return false;
    }
    matches!(f.return_type, HirType::I32 | HirType::Unit)
}

/// Emit `E0001` when the program declares no executable entry
/// point. Anchored at the file-start span (byte offset 0..0) so
/// the renderer always has something to point at — even on an
/// empty source — without reaching for a synthetic span.
pub(in crate::hir_builder) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let has_main = program.functions.iter().any(is_main_entry);
    if !has_main {
        errors.push(SemanticError::no_main_function(Span::new(0, 0)));
    }
}
