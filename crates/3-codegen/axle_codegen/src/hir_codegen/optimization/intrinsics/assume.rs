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

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::FunctionValue;

use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::ir::Cond;
use axle_codegen_kernel::module;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// LLVM symbol for the i1 `@llvm.assume(i1 %cond)` intrinsic — the
/// single source of the spelling is [`labels::LL_INTR_ASSUME`].
const INTR_ASSUME: &str = labels::LL_INTR_ASSUME;

/// Idempotently fetch / declare `@llvm.assume(i1)` on the module.
/// Public so the few hot-path sites that inline their own assume
/// emission (e.g. `alloc/arena_inline.rs`) can route through the
/// shared declaration and avoid emitting two `declare` lines per
/// module.
///
/// # Errors
/// Surfaces the kernel's [`module::get_or_declare_fn`] drift error (mapped to
/// `CodegenError`) if `@llvm.assume` is already declared on the module
/// with a signature other than `void(i1)`.
pub(in crate::hir_codegen) fn intr_assume<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    let i1_ty = context.bool_type();
    let signature = FnParams::new().and(i1_ty).fn_type_void(context);
    Ok(module::get_or_declare_fn(module, INTR_ASSUME, signature)?)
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
    cond: Cond<'ctx>,
) -> Result<(), CodegenError> {
    if cond.is_const_true() {
        return Ok(());
    }
    let assume_fn = intr_assume(cg.context, &cg.mcg.module)?;
    cg.ir().call(
        assume_fn,
        &CallArgs::new().and(cond.as_int()),
        labels::LL_NOOP,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_codegen_kernel::compare::IntCmp;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;
    use inkwell::context::Context;

    /// Build a bare `ProgramCodegen` with the builder positioned in a
    /// fresh `void()` function entry block, ready to emit an assume.
    fn cg_with_entry<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "assume_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let void_ty = context.void_type();
        let f = cg
            .mcg
            .module
            .add_function("probe", void_ty.fn_type(&[], false), None);
        let entry = cg.ir().append_in(f, "entry");
        cg.ir().position(entry);
        cg
    }

    /// `assume(i1 1)` (a literal true) is a useless instruction;
    /// `emit_assume` must skip it so the IR carries no `@llvm.assume`.
    #[test]
    fn assume_true_constant_is_noop() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let one = Cond::assume(context.bool_type().const_int(1, false));
        emit_assume(&mut cg, one).expect("emit_assume must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("@llvm.assume"),
            "assume(true) must be skipped; got:\n{ir}"
        );
    }

    /// A non-constant condition must emit a real `@llvm.assume` call.
    #[test]
    fn assume_dynamic_condition_emits_call() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        // A runtime fact: `icmp ne i64 %x, 0` built from an alloca load
        // so it isn't constant-folded.
        let i64_ty = context.i64_type();
        let slot = cg.ir().alloca_in_entry(i64_ty, "x").expect("alloca");
        let loaded = cg
            .ir()
            .load(i64_ty, slot, "v")
            .expect("load")
            .into_int_value();
        let cond = cg
            .ir()
            .int_compare(IntCmp::Ne, loaded, i64_ty.const_zero(), "ne")
            .expect("icmp");
        emit_assume(&mut cg, cond).expect("emit_assume must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            ir.contains("@llvm.assume"),
            "a dynamic condition must emit @llvm.assume; got:\n{ir}"
        );
    }
}
