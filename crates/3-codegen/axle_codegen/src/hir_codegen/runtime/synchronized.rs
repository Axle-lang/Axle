//! `synchronized (lock) { body }` lowering.
//!
//! Wraps `body` between `axle_mutex_lock(lock)` and
//! `axle_mutex_unlock(lock)` runtime calls. The unlock is registered
//! as a `Cleanup::MutexUnlock` on the per-function cleanup stack so
//! it runs both on normal block exit AND on early `return` / `throw`
//! that escape the synchronized body — without that, an early-exit
//! path would leak the mutex permanently.
//!
//! Entry: the statement payload carries [`MonitorExclusion`], sema's verdict on
//! whether anything can observe the exclusion. A `Vacuous` block lowers its body
//! alone — no lock, no cleanup frame, because a monitor nothing can contend for
//! is two FFI calls around work that needed neither. Exit: the body is emitted
//! and, on the `Observable` path, the lock is released exactly once on every way
//! out.

use axle_common::abi::symbol;
use axle_hir::{HirExpr, MonitorExclusion};

use axle_codegen_kernel::ir::Pointer;

use super::call_builder::RuntimeCall;
use super::{dispatch_stmt, Cleanup, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cleanup::emit_cleanup;
use crate::labels;

pub(in crate::hir_codegen) fn lower_synchronized<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lock: &HirExpr,
    body: &axle_hir::HirBlock,
    exclusion: MonitorExclusion,
) -> Result<(), CodegenError> {
    // A vacuous monitor takes nothing: no lock call, and no cleanup frame to
    // release it. Returning before the push is what keeps the pop below honest
    // — it is a tripwire that reports an unbalanced stack, so a site that
    // skipped the push and reached it would turn a working program into an
    // internal error.
    if exclusion == MonitorExclusion::Vacuous {
        return dispatch_stmt::lower_block(cg, body);
    }
    let lock_val = cg.lower_expr(lock)?;
    let lock_ptr = cg.as_ptr_or_spill(lock_val, labels::LL_SYNC_LOCK)?;
    mutex_call(cg, symbol::MUTEX_LOCK, lock_ptr)?;
    cg.state
        .scopes
        .cleanup_stack
        .push(vec![Cleanup::MutexUnlock(lock_ptr)]);
    // Pop unconditionally before propagating any body Err so the cleanup_stack
    // stays balanced — otherwise the next function inherits an orphan
    // MutexUnlock frame. A `Drop` guard can't run user code (`emit_cleanup` needs
    // `&mut cg`), so restore the stack manually.
    let body_result = dispatch_stmt::lower_block(cg, body);
    // The push above guarantees `Some` on every nominal path. A `None` means the
    // body emission popped a frame it does not own — a structural breach: an
    // `unwrap_or_default()` would skip the unlock loop and leak the mutex
    // permanently.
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
    lock_ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, sym)
        .arg(lock_ptr)
        .build(labels::LL_SYNC_CALL)?;
    Ok(())
}
