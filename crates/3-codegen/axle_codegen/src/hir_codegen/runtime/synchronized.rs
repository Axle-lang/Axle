//! `synchronized (lock) { body }` lowering.
//!
//! Wraps `body` between `axle_mutex_lock(lock)` and
//! `axle_mutex_unlock(lock)` runtime calls. The unlock is registered
//! as a `Cleanup::MutexUnlock` on the per-function cleanup stack so
//! it runs both on normal block exit AND on early `return` / `throw`
//! that escape the synchronized body — without that, an early-exit
//! path would leak the mutex permanently.

use super::call_builder::{RuntimeCall, RuntimeReturn};
use super::dispatch_stmt;
use super::{Cleanup, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cleanup::emit_cleanup;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirExpr;
use inkwell::values::PointerValue;

pub(in crate::hir_codegen) fn lower_synchronized<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lock: Option<&HirExpr>,
    body: &axle_hir::HirBlock,
) -> Result<(), CodegenError> {
    let lock_val = match lock {
        Some(l) => cg.lower_expr(l)?,
        None => cg.opaque_ptr_type().const_null().into(),
    };
    let lock_ptr = cg.as_ptr_or_spill(lock_val, labels::LL_SYNC_LOCK)?;
    mutex_call(cg, symbol::MUTEX_LOCK, lock_ptr)?;
    cg.state
        .scopes
        .cleanup_stack
        .push(vec![Cleanup::MutexUnlock(lock_ptr)]);
    // Pop unconditionally before propagating any body Err so the
    // cleanup_stack stays balanced — otherwise the next function
    // inherits an orphan MutexUnlock frame and `emit_pending_cleanups`
    // unlocks a null pointer at first exit. A `Drop` guard can't run
    // user code (`emit_cleanup` needs `&mut cg`) so we restore the
    // stack manually.
    let body_result = dispatch_stmt::lower_block(cg, body);
    // We pushed exactly one frame above, so the pop is `Some` on every
    // nominal path. A `None` here means the body emission popped a
    // frame it does not own — a structural invariant breach. Surface
    // it as a typed internal error rather than swallowing it: an empty
    // `unwrap_or_default()` would skip the unlock loop below and leak
    // the mutex permanently (a silent deadlock).
    let Some(frame) = cg.state.scopes.cleanup_stack.pop() else {
        return Err(internal_err(msg::cleanup_stack_unbalanced("synchronized")));
    };
    body_result?;
    // If the body terminated (return / throw / unconditional break),
    // `emit_pending_cleanups` already released this lock as part of
    // the walk; the popped frame is discarded. Otherwise we emit the
    // unlock here for the fall-through path.
    if !cg.current_block_is_terminated() {
        for cleanup in frame.iter().rev() {
            emit_cleanup(cg, *cleanup)?;
        }
    }
    Ok(())
}

fn mutex_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sym: &str,
    lock_ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::shaped(cg, sym, RuntimeReturn::Void)
        .arg_ptr(lock_ptr)
        .build(labels::LL_SYNC_CALL)?;
    Ok(())
}
