//! Function-level LLVM attributes beyond the existing `alwaysinline`.
//!
//! Sema's `analysis::inline_decision` stamps `HirFunction::inline_hint`
//! with one of three variants:
//!   - `Always`  → `alwaysinline`     (handled by `inline_hint::apply_if_trivial`)
//!   - `Hint`    → `inlinehint`       (handled here)
//!   - `None`    → no attribute
//!
//! This module's sole job is to translate the `Hint` variant into the
//! LLVM enum attribute. The two-detector duplication that previously
//! lived here (`is_trivial_single_return` + `body_stmt_count`) is
//! gone — sema owns the decision.

use crate::hir_codegen::ctx::attr;
use axle_hir::{HirFunction, InlineHint};
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Translate the sema-stamped [`InlineHint::Hint`] variant into the
/// LLVM `inlinehint` enum attribute. `Always` and `None` are
/// handled elsewhere (resp. `inline_hint::apply_if_trivial` and
/// the empty-stamp short-circuit).
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if matches!(f.inline_hint, InlineHint::Hint) {
        attr::api::add_fn_enum(context, llvm_fn, attr::names::FN_INLINEHINT);
    }
}

#[cfg(test)]
mod tests {
    // The two detectors that lived here moved to sema's
    // `analysis::inline_decision`; their unit tests live with the
    // decision logic. The remaining `apply` is a one-line
    // attribute-translation and doesn't need its own fixture.
}
