//! Post-call exception polling — `axle_has_exception()` check
//! inserted after every user-function call by `lower_llvm_call`.

use super::super::optimization::branch_weights::{self, BranchProfile};
use super::super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::super::ProgramCodegen;
use super::unwind::emit_unwind_propagation;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::symbol;

/// Emit the post-call exception-polling check. Inserted by
/// `lower_llvm_call` after every user-function call — checks
/// `axle_has_exception()`; on hit, either routes into the current
/// try-scope's dispatch BB (loading ptr + class_id from the runtime
/// thread-locals) or runs the propagation chain (cleanups + return
/// undef OR `axle_unhandled_exception` for `main`).
///
/// The hot path (no exception) becomes a single load + zero-branch.
/// LLVM would fold the load across consecutive call sites if
/// `axle_has_exception` carried the `memory(read)` attribute (LLVM
/// 18 retired `readonly` as a fn-attr in favour of typed memory
/// effects). inkwell 0.6 doesn't expose the typed builder, so the
/// attribute is deferred — the function does carry `nounwind`
/// today via `runtime_attrs::apply_runtime_purity_attrs`, which
/// already lets LLVM elide unwind tables.
pub(in crate::hir_codegen) fn emit_post_call_unwind_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let bool_ty = cg.context.bool_type();
    let i32_ty = cg.context.i32_type();
    let ptr_ty = cg.opaque_ptr_type();

    // Skip the check when the current block is already terminated —
    // the call we just emitted may have been a tail-call wrapped in
    // its own terminator, in which case appending more IR here
    // would emit dead code.
    if cg.current_block_is_terminated() {
        return Ok(());
    }

    let has_exc = RuntimeCall::new(
        cg,
        symbol::HAS_EXCEPTION,
        RuntimeReturn::Basic(bool_ty.into()),
    )
    .build(labels::LL_THROW_CALL)?
    .ok_or_else(|| internal_err(msg::AXLE_HAS_EXCEPTION_NO_VALUE))?
    .into_int_value();

    let unwind_bb = cg
        .context
        .append_basic_block(function, labels::LL_POST_CALL_UNWIND);
    let normal_bb = cg
        .context
        .append_basic_block(function, labels::LL_POST_CALL_CONT);
    let branch_inst = cg
        .mcg
        .builder
        .build_conditional_branch(has_exc, unwind_bb, normal_bb)?;
    // Audit-opt P1.6: tag the unwind path as cold (1 / 2000) so
    // LLVM's CFG layout pushes the propagation block out of the
    // hot path. Critical for the polling model — without the
    // hint, the branch predictor + block reordering treat the two
    // edges as equally likely.
    branch_weights::attach(cg.context, branch_inst, BranchProfile::ExceptionUnwind);

    // Unwind path.
    cg.mcg.builder.position_at_end(unwind_bb);
    if let Some(scope) = cg.state.try_catch_stack.last().copied() {
        // Emit cleanups registered *inside* the try body (above
        // the try's snapshot depth). Without this, a polled
        // exception that bubbles up through the try-scope leaks
        // any `synchronized` lock pushed inside the try. Cleanups
        // englobing the try are left for the function-leaving
        // unwind path so we don't double-unlock when the catch
        // matches and control eventually exits the englobing
        // scope normally.
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        // Read class_id (non-clearing) BEFORE take_exception (which
        // clears both slots). Then store both into the try-scope's
        // dispatch allocas and branch — same shape as a direct
        // in-scope throw via `TryScope::store_and_branch`.
        let class_val = RuntimeCall::new(
            cg,
            symbol::CURRENT_EXCEPTION_CLASS_ID,
            RuntimeReturn::Basic(i32_ty.into()),
        )
        .build(labels::LL_THROW_CALL)?
        .ok_or_else(|| internal_err(msg::AXLE_CURRENT_EXC_CLASS_ID_NO_VALUE))?
        .into_int_value();
        let ptr_val = RuntimeCall::new(
            cg,
            symbol::TAKE_EXCEPTION,
            RuntimeReturn::Basic(ptr_ty.into()),
        )
        .build(labels::LL_THROW_CALL)?
        .ok_or_else(|| internal_err(msg::AXLE_TAKE_EXCEPTION_NO_VALUE))?
        .into_pointer_value();
        scope.store_and_branch(cg, ptr_val, class_val)?;
    } else {
        emit_unwind_propagation(cg)?;
    }

    // Continue normal control flow.
    cg.mcg.builder.position_at_end(normal_bb);
    Ok(())
}
