//! `@llvm.assume(i1 cond)` emission helper.
//!
//! LLVM uses `@llvm.assume(i1)` as a static fact about the
//! surrounding context — the optimiser is free to propagate the
//! truth of `cond` to every block dominated by the call. Common
//! axle sites :
//!
//! - **Arena fast-path** : `assume(base != null)` (already in
//!   `alloc/arena_inline.rs`).
//! - **Runtime guard ok-block** : after `emit_runtime_guard`
//!   branches into the ok-block, `assume(!bad)` lets LLVM
//!   propagate the guarded invariant downstream — e.g. after a
//!   `count > 0` check, every later use of `count` knows it's
//!   positive.
//!
//! The helper declares the intrinsic lazily (one decl per
//! module) and emits the call at the builder's current position.

use super::super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, IntValue};

/// LLVM symbol for the i1 `@llvm.assume(i1 %cond)` intrinsic.
const INTR_ASSUME: &str = "llvm.assume";

/// Idempotently fetch / declare `@llvm.assume(i1)` on the module.
/// Public so the few hot-path sites that inline their own assume
/// emission (e.g. `alloc/arena_inline.rs`) can route through the
/// shared declaration and avoid emitting two `declare` lines per
/// module.
pub(in crate::hir_codegen) fn intr_assume<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(INTR_ASSUME) {
        return f;
    }
    let i1_ty = context.bool_type();
    let void_ty = context.void_type();
    let fn_ty = void_ty.fn_type(&[i1_ty.into()], false);
    module.add_function(INTR_ASSUME, fn_ty, None)
}

/// Emit `call void @llvm.assume(i1 %cond)` at the builder's
/// current position. The caller has already built `cond` and is
/// positioned in the block where the assertion holds.
///
/// No-op when `cond` is a literal `1` constant — LLVM treats
/// `assume(true)` as a useless instruction anyway, and skipping
/// keeps the IR readable on synthetic-guard paths that fold to
/// trivially-true.
pub(in crate::hir_codegen) fn emit_assume<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    if matches!(cond.get_zero_extended_constant(), Some(1)) {
        return Ok(());
    }
    let assume_fn = intr_assume(cg.context, &cg.mcg.module);
    cg.mcg
        .builder
        .build_call(assume_fn, &[cond.into()], labels::LL_NOOP)?;
    Ok(())
}
