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
//! (`axle_sema::hir_analyses::inline_decision::run`) and
//! is stamped on `HirFunction.inline_hint`. This file reads the
//! stamp and applies the matching LLVM attribute — no HIR-shape
//! inspection — "codegen reads, sema decides".

use inkwell::context::Context;
use inkwell::values::FunctionValue;

use axle_codegen_kernel::annotate;
use axle_codegen_kernel::annotate::AttrKind;
use axle_hir::{HirFunction, InlineHint};

/// Public entry point used by `functions::declare`. Reads
/// `f.inline_hint` (stamped by sema) and applies the matching LLVM
/// attribute. `InlineHint::None` is a no-op.
pub(in crate::hir_codegen) fn apply_if_trivial<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if matches!(f.inline_hint, InlineHint::Always) {
        annotate::apply_fn_attr(context, llvm_fn, AttrKind::Alwaysinline);
    }
}
