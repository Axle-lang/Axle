//! Unwind-path terminators and propagation.
//!
//! `emit_unwind_terminator` closes the current block with the shape the
//! function needs: `axle_unhandled_exception` + `unreachable` for `main`, a
//! tagged return for a frame that reports through its return, `ret undef`
//! otherwise so the caller's polling check picks the exception up frame by frame.
//!
//! `emit_unwind_propagation` runs the full cleanup chain, then hands the failure
//! out of the frame. Post-call polling uses it when no try-scope is active, and
//! `rethrow_exception` when no outer scope exists.
//!
//! `rethrow_exception` is the "no catch matched" tail of a dispatch chain: into
//! the outer try-scope when there is one, else out of the frame.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use super::exit_release::OwedAtTry;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::cleanup::steps;
use crate::hir_codegen::ctx::{ExitRelease, PendingException};
use crate::hir_codegen::exit::FailureTag;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Closes the current block with the terminator its function's shape asks for
/// (module doc).
///
/// Cleanups are the caller's: the terminator alone is what the direct-throw and
/// post-call propagation paths share.
pub(in crate::hir_codegen) fn emit_unwind_terminator(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let is_main = cg.current_fn().is_some_and(|f| f.is_program_entry());
    if is_main {
        RuntimeCall::new(cg, symbol::UNHANDLED_EXCEPTION).build(labels::LL_THROW_CALL)?;
        cg.ir().unreachable()?;
        return Ok(());
    }
    // A tagged frame reports the failure in its own return: the caller reads
    // the tag instead of probing the runtime slot.
    if cg.current_fn_takes_failure_slot() {
        return cg.emit_tagged_return(FailureTag::Left, None);
    }
    let function = cg.current_function()?;
    match function.repr().returns() {
        None => {
            cg.ir().ret(None)?;
        }
        Some(ret_ty) => {
            let undef = cg.undef_of(ret_ty)?;
            cg.ir().ret(Some(undef))?;
        }
    }
    Ok(())
}

/// The cleanup chain, then the failure handed out of the frame by
/// [`emit_failure_exit`]: the propagation path with no try-scope active.
///
/// The caller takes the exception into SSA *before* running any active
/// `finally` (so a call inside a `finally` cannot re-observe a pending
/// exception); the runtime thread-local is therefore clear here and the
/// `(value, class_id)` pair is all that is left of the failure.
pub(super) fn emit_unwind_propagation<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    value: Pointer<'ctx>,
    class_id: Int<'ctx>,
) -> Result<(), CodegenError> {
    steps::emit(cg)?;
    emit_failure_exit(cg, value, class_id)
}

/// Hands the failure `(value, class_id)` to the frame's caller, the way that
/// caller looks for it, and closes the block.
///
/// A tagged frame writes the record it was given and returns the tag; any other
/// frame re-arms the runtime slot with `__axle_throw` and takes its ordinary
/// terminator. The two ends of the transport meet here and in the reading of
/// `FailureSource`.
pub(super) fn emit_failure_exit<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    value: Pointer<'ctx>,
    class_id: Int<'ctx>,
) -> Result<(), CodegenError> {
    if cg.current_fn_takes_failure_slot() {
        let record = cg.failure_record()?;
        cg.write_failure_record(record, value, class_id)?;
        return emit_unwind_terminator(cg);
    }
    RuntimeCall::new(cg, symbol::THROW)
        .arg(value)
        .arg(class_id)
        .build(labels::LL_THROW_CALL)?;
    emit_unwind_terminator(cg)
}

/// The "no catch matched" tail of a dispatch chain (module doc): into the
/// outer try-scope's slots when there is one, otherwise out of the frame.
///
/// The out-of-frame path fires the cleanup chain here because the originating
/// throw only emitted the cleanups *above* its own try-scope depth; a
/// `synchronized` enclosing the rethrown try is still pending and would leak.
///
/// `releases` are the exit releases of the sites routed into the `try` being
/// left. Each owes one level here, replayed after the `finally` above; the rest
/// travels with the exception to the scope that receives it.
pub(super) fn rethrow_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    exception: PendingException<'ctx>,
    mut releases: Vec<ExitRelease>,
) -> Result<(), CodegenError> {
    let target_scope = cg.state.scopes.innermost_try();
    // A `try` nested in a catch body of `try … finally` leaves a construct whose
    // scope is already popped, so the dispatch blocks cannot reach its `finally`.
    cg.emit_finallies_above_depth(target_scope.map_or(0, |scope| scope.finally_depth))?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    // The exception leaves this `try`, so what its site withheld from the
    // handlers of this `try` is owed here, after the `finally` bodies above.
    let owed = OwedAtTry::leaving_try(&mut releases);
    cg.emit_exit_release(exception.exit_release, &owed)?;
    let Some(outer) = target_scope else {
        return emit_unwind_propagation(cg, exception.object, exception.class_id);
    };
    // Cleanups between the outer try and this site leave their scope; those
    // enclosing the outer try stay pending.
    cg.emit_cleanups_above_depth(outer.cleanup_depth)?;
    // A caught object abandoned between this site and the outer try is released;
    // one whose handler sits *inside* the outer try is below its floor and keeps
    // its own exit.
    cg.emit_caught_exception_frees_above_depth(outer.caught_exception_depth)?;
    // The exception's raising sites belong to the scope holding it.
    cg.state.scopes.adopt_exit_releases(releases)?;
    outer.receive(cg, exception)
}
