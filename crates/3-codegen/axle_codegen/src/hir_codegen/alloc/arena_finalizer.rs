//! The arena's finalizer ABI, emitted: registration, watermark, and run.
//!
//! An arena rewind reclaims chunks as raw bytes with no record of what lived in
//! them, which would skip the teardown of any class that has one. The runtime
//! keeps a list of the objects that **asked**, and these three emitters are how a
//! compiled program asks. Kept apart from [`super::arena_inline`] (where the next
//! object goes) because this is about what leaving a scope owes: the two share
//! the arena and no fast-path global.
//!
//! Entry: sema stamped which allocations register
//! ([`axle_hir::HirArenaAllocation::finalizer`]) and which functions contain one
//! ([`axle_hir::HirFunction::uses_arena_finalizers`]). Exit: a registering scope
//! is bracketed by a watermark capture at its mark and a run before its rewind;
//! any other emits none of the three, so plain data pays no call or comparison.

use axle_common::abi::symbol;
use axle_hir::FunctionId;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Pointer};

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
pub(in crate::hir_codegen) fn emit_push<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    obj: Pointer<'ctx>,
    dtor: FunctionId,
) -> Result<(), CodegenError> {
    let push = cg.declare_runtime(symbol::ARENA_PUSH_FINALIZER)?;
    let dtor_fn = cg.resolve_function(dtor)?;
    cg.ir().call(
        push,
        &CallArgs::new().and(obj).and(dtor_fn.address()),
        labels::LL_ARENA_PUSH_FINALIZER,
    )?;
    Ok(())
}

/// The arena's finalizer-registration count: this frame's watermark.
///
/// `i64 axle_arena_finalizers_len()`, a real call rather than an inlined global
/// like the bump position: it is read once per arena scope, on a path that
/// already crosses the FFI boundary for the registrations, so a thread-local
/// global would buy nothing and add an invariant to the fast path's five.
pub(in crate::hir_codegen) fn emit_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<Int<'ctx>, CodegenError> {
    let f = cg.declare_runtime(symbol::ARENA_FINALIZERS_LEN)?;
    let site = cg
        .ir()
        .call(f, &CallArgs::new(), labels::LL_ARENA_FINALIZER_MARK)?;
    let v = cg.call_basic_value(site, msg::ARENA_FINALIZERS_LEN_NO_VALUE)?;
    downcast::expect_int(v, "axle_arena_finalizers_len answers an i64 count")
        .map_err(CodegenError::from)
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
pub(in crate::hir_codegen) fn emit_run_to<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    watermark: Int<'ctx>,
) -> Result<(), CodegenError> {
    let f = cg.declare_runtime(symbol::ARENA_RUN_FINALIZERS_TO)?;
    cg.ir().call(
        f,
        &CallArgs::new().and(watermark),
        labels::LL_ARENA_RUN_FINALIZERS,
    )?;
    Ok(())
}
