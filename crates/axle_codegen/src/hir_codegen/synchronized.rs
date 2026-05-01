//! `synchronized (lock) { body }` lowering.
//!
//! Wraps `body` between `axle_mutex_lock(lock)` and
//! `axle_mutex_unlock(lock)` runtime calls. The unlock is registered
//! as a `Cleanup::MutexUnlock` on the per-function cleanup stack so
//! it runs both on normal block exit AND on early `return` / `throw`
//! that escape the synchronized body — without that, an early-exit
//! path would leak the mutex permanently (audit
//! `axle_unfinished_audit.md` §1).

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::{Cleanup, ProgramCodegen};
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirExpr;

pub(super) fn synchronized_stmt<'ctx, 'hir>(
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
        .cleanup_stack
        .push(vec![Cleanup::MutexUnlock(lock_ptr)]);
    super::stmt::lower_block(cg, body)?;
    // Pop the frame we pushed. If the body terminated (return /
    // throw / unconditional break), `emit_pending_cleanups` already
    // released this lock as part of the walk; the popped frame is
    // discarded. Otherwise we emit the unlock here for the
    // fall-through path.
    let frame = cg.state.cleanup_stack.pop().unwrap_or_default();
    if !cg.current_block_is_terminated() {
        for cleanup in frame.iter().rev() {
            emit_cleanup(cg, *cleanup)?;
        }
    }
    Ok(())
}

/// Emit a single cleanup action at the current builder position.
/// Centralised so the per-variant LLVM call lives in one place; the
/// caller (`synchronized_stmt` for normal exit, `emit_pending_cleanups`
/// for `return` / `throw`) just decides ordering.
pub(crate) fn emit_cleanup<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cleanup: Cleanup<'ctx>,
) -> Result<(), CodegenError> {
    match cleanup {
        Cleanup::MutexUnlock(lock_ptr) => mutex_call(cg, symbol::MUTEX_UNLOCK, lock_ptr),
    }
}

fn mutex_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sym: &str,
    lock_ptr: inkwell::values::PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, sym, RuntimeReturn::Void)
        .arg_ptr(lock_ptr)
        .build(labels::LL_SYNC_CALL)?;
    Ok(())
}
