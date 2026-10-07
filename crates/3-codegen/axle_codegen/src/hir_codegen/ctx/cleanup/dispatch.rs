//! Per-variant dispatcher for [`crate::hir_codegen::ctx::Cleanup`].
//!
//! Lives next to the rest of the cleanup-chain machinery
//! (`cleanup_chain` for the stack flush, `steps` for the
//! ordered chain both exits run) so every "drain a Cleanup" path sits under one
//! roof. The `match` here is exhaustive (CONV-003): every `Cleanup`
//! variant routes through this single dispatcher rather than through
//! construct-specific lowering, so the unlock emission has one home.

use axle_common::abi::symbol;

use crate::error::CodegenError;
use crate::hir_codegen::ctx::emit_state::Cleanup;
use crate::hir_codegen::ctx::ProgramCodegen;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::labels;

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
            RuntimeCall::new(cg, symbol::MUTEX_UNLOCK)
                .arg(lock_ptr)
                .build(labels::LL_SYNC_CALL)?;
            Ok(())
        }
    }
}
