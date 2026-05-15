//! `alwaysinline` LLVM attribute — lowering only.
//!
//! At -O0 LLVM's inliner is disabled, so even one-line helpers
//! (`fn add(a, b) : i32 { return a + b; }`) round-trip through a
//! call instruction. Tagging trivial functions with `alwaysinline`
//! makes the inliner run on them regardless of the opt level —
//! micro-benchmarks and step-through debuggers stop seeing dozens
//! of trampoline frames for what should be a single `add`.
//!
//! The "is this trivial?" decision lives in sema
//! (`axle_sema::hir_builder::analysis::inline_decision::run`) and
//! is stamped on `HirFunction.inline_hint`. This file reads the
//! stamp and applies the matching LLVM attribute — no HIR-shape
//! inspection. Audit V2 phase 4 #21 — "codegen reads, sema decides".

use super::super::ctx::attr;
use axle_hir::{HirFunction, InlineHint};
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Public entry point used by `functions::declare`. Reads
/// `f.inline_hint` (stamped by sema) and applies the matching LLVM
/// attribute. `InlineHint::None` is a no-op.
pub(in crate::hir_codegen) fn apply_if_trivial<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if matches!(f.inline_hint, InlineHint::Always) {
        attr::api::add_fn_enum(context, llvm_fn, attr::names::FN_ALWAYSINLINE);
    }
}
