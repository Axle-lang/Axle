//! Unwind-path terminators and propagation.
//!
//! `emit_unwind_terminator` closes the current basic block with the
//! right shape for the function: `axle_unhandled_exception +
//! unreachable` for `main`, `return undef` otherwise so the caller's
//! polling check picks the exception up frame by frame.
//!
//! `emit_unwind_propagation` runs the full cleanup chain followed by
//! `emit_unwind_terminator`. Used by post-call polling when no
//! try-scope is active.
//!
//! `rethrow_exception` is the "no catch matched" tail of a dispatch
//! chain. Routes to an outer try-scope if available, else runs the
//! standard cleanup chain and emits the runtime abort.

use axle_common::abi::symbol;

use axle_codegen_kernel::ir::{Int, Pointer};

use crate::error::CodegenError;
use crate::hir_codegen::ctx::cleanup::steps;
use crate::hir_codegen::ctx::{ExitRelease, PendingException};
use crate::hir_codegen::exit::FailureTag;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Close the current basic block with the terminator its function's shape
/// asks for (module doc).
///
/// Cleanups are the caller's responsibility — this emits the terminator
/// instruction alone, which is what lets the direct-throw and post-call
/// propagation paths share it.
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
/// [`emit_failure_exit`] — the propagation path with no try-scope active.
///
/// The caller takes the exception into SSA *before* running any active
/// `finally` (so a call inside a `finally` cannot re-observe a pending
/// exception), so the runtime thread-local is clear here and the
/// `(value, class_id)` pair is all that is left of the failure.
pub(super) fn emit_unwind_propagation<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    value: Pointer<'ctx>,
    class_id: Int<'ctx>,
) -> Result<(), CodegenError> {
    steps::emit(cg)?;
    emit_failure_exit(cg, value, class_id)
}

/// Hand the failure `(value, class_id)` to the frame's caller, by the way that
/// caller looks for it, and close the block.
///
/// A tagged frame writes the record it was given and returns the tag; any other
/// frame re-arms the runtime slot with `__axle_throw` and takes its ordinary
/// terminator. The two ends of the transport meet here and in
/// [`super::post_call_check::FailureSource`], and nowhere else.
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
/// outer try-scope's slots when there is one, otherwise the abort.
///
/// The propagation path fires the cleanup chain here because the originating
/// throw only emitted the cleanups *above* its own try-scope depth — any
/// `synchronized` englobing the rethrown try is still pending and would
/// otherwise leak. The abort that ends the path never returns, so this is the
/// last chance to release them before the frame is unwound.
///
/// `releases` are the exit releases of the sites routed into the `try` being
/// left: they travel with the exception to the scope that now holds it, or are
/// replayed when it leaves the frame.
pub(super) fn rethrow_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    exception: PendingException<'ctx>,
    releases: Vec<ExitRelease>,
) -> Result<(), CodegenError> {
    let target_scope = cg.state.scopes.innermost_try();
    // The `finally` of every construct this rethrow abandons runs first: a `try`
    // nested in a catch body of a `try … finally` leaves that construct's
    // protected region, whose scope is already popped, so the dispatch blocks
    // cannot reach its `finally`.
    cg.emit_finallies_above_depth(target_scope.map_or(0, |scope| scope.finally_depth))?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    let Some(outer) = target_scope else {
        // No outer try: the exception leaves the frame, so what its site withheld
        // is owed now — after the `finally` bodies that ran before this point.
        cg.emit_exit_release(exception.exit_release, &releases)?;
        // The same chain the standalone post-call propagation runs.
        return emit_unwind_propagation(cg, exception.object, exception.class_id);
    };
    // Cleanups registered between the outer try and this rethrow site are
    // leaving their scope, so the catch handler must see them gone;
    // cleanups englobing the outer try stay pending.
    cg.emit_cleanups_above_depth(outer.cleanup_depth)?;
    // A caught object abandoned between the rethrow site and the outer try
    // is released here; one whose handler sits *inside* the outer try is
    // below its floor and keeps its own exit.
    cg.emit_caught_exception_frees_above_depth(outer.caught_exception_depth)?;
    // The sites whose exception this was now belong to the scope holding it.
    cg.state.scopes.adopt_exit_releases(releases)?;
    outer.receive(cg, exception)
}
