//! Per-variant dispatcher for [`crate::hir_codegen::ctx::Cleanup`].
//!
//! Moved here from `runtime/synchronized.rs`.
//! `synchronized.rs` only knows about mutex lock/unlock; once a
//! second `Cleanup` variant lands (`DeferredFree`, `ArenaUnpin`, …)
//! the dispatcher would have nothing to do with mutexes anymore.
//! Co-locating it with the rest of the cleanup-chain machinery
//! (`cleanup_chain` for the stack flush, `unwind_chain` for the
//! unwind sequence) keeps every "drain a Cleanup" path under one
//! roof.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::emit_state::Cleanup;
use crate::hir_codegen::ctx::ProgramCodegen;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::labels;
use axle_common::abi::symbol;

/// Emit a single cleanup action at the current builder position.
///
/// The caller (`synchronized_stmt` for normal exit,
/// `emit_cleanups_above_depth` for `return` / `throw` paths) is
/// responsible for ordering — this helper only owns the per-variant
/// LLVM emission.
pub(in crate::hir_codegen) fn emit_cleanup<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cleanup: Cleanup<'ctx>,
) -> Result<(), CodegenError> {
    match cleanup {
        Cleanup::MutexUnlock(lock_ptr) => {
            RuntimeCall::new(cg, symbol::MUTEX_UNLOCK, RuntimeReturn::Void)
                .arg_ptr(lock_ptr)
                .build(labels::LL_SYNC_CALL)?;
            Ok(())
        }
    }
}
