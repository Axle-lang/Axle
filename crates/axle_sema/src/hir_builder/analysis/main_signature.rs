//! Per-function "effective return type" analysis.
//!
//! Iterates the program, applying
//! [`axle_hir::HirFunction::promote_main_signature`] to every
//! function. The promotion rule itself lives on the HIR type so
//! codegen-side test fixtures can reach it without depending on
//! sema — "codegen reads, sema decides".

use axle_hir::HirProgram;

/// Run the main-signature promotion over every function in
/// `program`, writing the result to each
/// [`axle_hir::HirFunction::effective_return_type`].
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.promote_main_signature();
    }
}
