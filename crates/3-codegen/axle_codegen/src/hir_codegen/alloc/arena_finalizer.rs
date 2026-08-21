//! The arena's finalizer ABI, emitted — registration, watermark, and run.
//!
//! # Pipeline role
//!
//! An arena rewind reclaims chunks as raw bytes with no record of what lived in
//! them. That is its whole performance claim, and the reason a class whose
//! teardown does something could not be arena-resident: the reset would skip
//! it. The runtime answers with a list of the objects that **asked**, and these
//! three emitters are how a compiled program asks.
//!
//! Kept apart from [`super::arena_inline`] — the bump / mark / rewind fast path
//! — because they answer a different question. That module is about *where the
//! next object goes*; this one is about *what leaving a scope owes*. They share
//! the arena and nothing else: none of these three touches a fast-path global,
//! and the fast path never registers anything.
//!
//! # Entry / exit invariants
//!
//! Entry: sema has stamped which allocations register
//! ([`axle_hir::HirArenaAllocation::finalizer`]) and which functions contain one
//! ([`axle_hir::HirFunction::uses_arena_finalizers`]). Exit: a scope that
//! registers is bracketed by a watermark capture at its mark and a run before
//! its rewind; a scope that does not emits none of the three, so a program of
//! plain data pays neither a call nor a comparison.

use axle_codegen_kernel::expect_int;
use axle_common::abi::symbol;
use axle_hir::FunctionId;
use inkwell::values::{IntValue, PointerValue};

use crate::error::{msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Hand one arena-resident object's destructor to the allocator.
///
/// `void axle_arena_push_finalizer(ptr obj, ptr dtor)` — the object plus its
/// destructor as a bare function pointer, the same shape every other
/// codegen→runtime function-pointer crossing uses.
///
/// Emitted **after** the constructor: the list is walked at the rewind and each
/// entry's destructor runs over the object, so an entry filed ahead of
/// construction would name storage a throw could leave half-built.
///
/// # Errors
/// Propagates the declaration or call emission failure.
pub(in crate::hir_codegen) fn emit_push<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    obj: PointerValue<'ctx>,
    dtor: FunctionId,
) -> Result<(), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let push = cg.declare_runtime_fn(symbol::ARENA_PUSH_FINALIZER, fn_ty)?;
    let dtor_fn = cg.resolve_function(dtor)?;
    cg.ir().call(
        push,
        &[
            obj.into(),
            dtor_fn.as_global_value().as_pointer_value().into(),
        ],
        labels::LL_ARENA_PUSH_FINALIZER,
    )?;
    Ok(())
}

/// Capture the arena's finalizer-registration count — this frame's watermark.
///
/// `i64 axle_arena_finalizers_len()`. A real call, not an inlined global load
/// like the bump position: the count is read **once per arena scope**, on a path
/// that already crosses the FFI boundary for the registrations themselves, so a
/// thread-local global plus its write-back discipline would buy nothing and add
/// a fourth invariant to the five the fast path already maintains.
///
/// # Errors
/// Propagates the declaration or call emission failure.
pub(in crate::hir_codegen) fn emit_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let f = cg.declare_runtime_fn(symbol::ARENA_FINALIZERS_LEN, i64_ty.fn_type(&[], false))?;
    let site = cg.ir().call(f, &[], labels::LL_ARENA_FINALIZER_MARK)?;
    let v = cg.call_basic_value(site, msg::ARENA_FINALIZERS_LEN_NO_VALUE.to_string())?;
    expect_int(v, "axle_arena_finalizers_len answers an i64 count").map_err(CodegenError::from)
}

/// Run the teardowns this scope registered, back down to `watermark`.
///
/// `void axle_arena_run_finalizers_to(i64)`, emitted immediately **before** the
/// rewind on every exit edge: the objects live in the chunks the rewind is about
/// to recycle, so afterwards each destructor would be handed storage already on
/// the freelist.
///
/// Emitted only in a scope that registered something. The runtime drains the
/// entries it runs, so an unwind edge and a normal exit crossing the same
/// watermark cannot double-run one.
///
/// # Errors
/// Propagates the declaration or call emission failure.
pub(in crate::hir_codegen) fn emit_run_to<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    watermark: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let fn_ty = cg.context.void_type().fn_type(&[i64_ty.into()], false);
    let f = cg.declare_runtime_fn(symbol::ARENA_RUN_FINALIZERS_TO, fn_ty)?;
    cg.ir()
        .call(f, &[watermark.into()], labels::LL_ARENA_RUN_FINALIZERS)?;
    Ok(())
}
