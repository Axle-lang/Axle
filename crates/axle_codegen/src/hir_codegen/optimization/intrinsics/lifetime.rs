//! `@llvm.lifetime.start` / `@llvm.lifetime.end` intrinsics around
//! stack allocations.
//!
//! Win: the LLVM stack-colouring pass can reuse a single physical
//! slot for two disjoint Axle allocas once
//! it sees the lifetime markers — without them every alloca pins
//! its slot for the function's full duration.
//!
//! ## Coverage
//!
//! Function-scope. Every call to
//! [`crate::hir_codegen::optimization::ProgramCodegen::build_entry_alloca`] registers
//! the alloca with the per-function tracker; every clean function
//! exit ([`crate::hir_codegen::optimization::exit::ExitReason`]) emits a matching
//! `lifetime.end` for each registered alloca. Throw / unreachable
//! paths skip emission — they're terminators that LLVM treats as
//! escapes anyway, so an extra lifetime.end is redundant.
//!
//! ## Deferred to a follow-up
//!
//! Lexical-scope precision. A `for { let tmp = … }` allocates
//! `tmp` in the entry block (LLVM idiom); a tighter `lifetime.end`
//! placed at the closing `}` instead of the function end would let
//! the colourer reuse the slot for any sibling scope. Doing this
//! correctly needs a HIR-side scope tracker, kept separate from
//! the metadata wiring.

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{FunctionValue, PointerValue};
use inkwell::AddressSpace;

const INTR_LIFETIME_START: &str = "llvm.lifetime.start.p0";
const INTR_LIFETIME_END: &str = "llvm.lifetime.end.p0";

/// One registered alloca: the pointer plus the element type whose
/// `size_of()` constant feeds the intrinsic's `i64 size` operand.
#[derive(Clone, Copy)]
pub(crate) struct LifetimeSlot<'ctx> {
    pub(crate) ptr: PointerValue<'ctx>,
    pub(crate) ty: BasicTypeEnum<'ctx>,
}

/// Idempotently fetch / declare the `llvm.lifetime.start.p0`
/// intrinsic on the module.
fn intr_start<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(INTR_LIFETIME_START) {
        return f;
    }
    let ptr_ty = context.ptr_type(AddressSpace::default());
    let i64_ty = context.i64_type();
    let void_ty = context.void_type();
    let fn_ty = void_ty.fn_type(&[i64_ty.into(), ptr_ty.into()], false);
    module.add_function(INTR_LIFETIME_START, fn_ty, None)
}

/// Idempotently fetch / declare the `llvm.lifetime.end.p0`
/// intrinsic on the module.
fn intr_end<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(INTR_LIFETIME_END) {
        return f;
    }
    let ptr_ty = context.ptr_type(AddressSpace::default());
    let i64_ty = context.i64_type();
    let void_ty = context.void_type();
    let fn_ty = void_ty.fn_type(&[i64_ty.into(), ptr_ty.into()], false);
    module.add_function(INTR_LIFETIME_END, fn_ty, None)
}

/// Emit `llvm.lifetime.start(i64 -1, ptr)` at the builder's current
/// position. The size operand uses LLVM's "whole allocation" sentinel
/// (`-1`) — `BasicTypeEnum::size_of()` returns a `ptrtoint(GEP)`
/// constant expression which the intrinsic's `immarg i64` operand
/// rejects. Stack-colouring still benefits from the `-1` form: the
/// pass uses lifetime markers to bound *when* the slot is live, not
/// to know its exact size.
pub(in crate::hir_codegen) fn emit_start<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &inkwell::builder::Builder<'ctx>,
    slot: LifetimeSlot<'ctx>,
) {
    let f = intr_start(context, module);
    // Size operand `-1` is LLVM's "whole allocation" sentinel.
    let size = context.i64_type().const_int(u64::MAX, true);
    // Builder error is swallowed by design: lifetime markers are a
    // pure stack-colouring hint to LLVM. A failure to emit one
    // pessimises layout but cannot produce incorrect code, so we
    // never want to abort compilation over it.
    let _ = builder.build_call(f, &[size.into(), slot.ptr.into()], "");
    // `slot.ty` is part of the public signature; bind it so the
    // unused-arg lint stays quiet when the size-of path is dropped.
    let _: BasicTypeEnum<'_> = slot.ty;
}

/// Emit `llvm.lifetime.end(i64 -1, ptr)`. Symmetric counterpart to
/// [`emit_start`].
pub(in crate::hir_codegen) fn emit_end<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &inkwell::builder::Builder<'ctx>,
    slot: LifetimeSlot<'ctx>,
) {
    let f = intr_end(context, module);
    let size = context.i64_type().const_int(u64::MAX, true);
    // See `emit_start` for why the builder error is swallowed.
    let _ = builder.build_call(f, &[size.into(), slot.ptr.into()], "");
    let _: BasicTypeEnum<'_> = slot.ty;
}
