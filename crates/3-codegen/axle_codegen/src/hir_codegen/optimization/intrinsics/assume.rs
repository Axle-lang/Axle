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
//! The helper declares the intrinsic lazily (one decl per module); the
//! kernel's range-assume door and the inline arena path emit the call.

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::ir::{Context, Function};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::module::Module;

use crate::error::CodegenError;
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
) -> Result<Function<'ctx>, CodegenError> {
    let i1_ty = context.types().bool();
    let signature = FnParams::new().and(i1_ty).fn_type_void(context.types());
    Ok(module::get_or_declare_fn(module, INTR_ASSUME, signature)?)
}
