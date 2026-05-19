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

use super::super::ctx::cleanup::unwind_chain;
use super::super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::symbol;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Terminate the current basic block on the unwind path. For
/// `main`, calls `axle_unhandled_exception()` (`-> !`) followed by
/// `unreachable` so the user-visible behaviour (uncaught throw →
/// process exit 1) is preserved. For any other function, returns
/// `undef` of the function's return type — the caller's polling
/// check picks the exception up via `axle_has_exception` and the
/// chain unwinds frame by frame.
///
/// Cleanups (emit_pending_cleanups / flush_pending_defers /
/// emit_arena_reset_if_used) are the caller's responsibility — this
/// function only emits the terminator instruction so it can be
/// shared between the direct-throw and post-call propagation
/// paths.
pub(in crate::hir_codegen) fn emit_unwind_terminator<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    // Compare bytes against the canonical `fn_name::MAIN` literal:
    // a non-UTF-8 function name (which the LLVM API permits in
    // principle, even if our pipeline never produces one) can never
    // equal the UTF-8 literal `MAIN`, so byte-comparison short-
    // circuits to the non-main branch without silently masking the
    // anomaly behind a `.unwrap_or("")` fallback.
    let is_main = function.get_name().to_bytes() == axle_common::abi::fn_name::MAIN.as_bytes();
    if is_main {
        RuntimeCall::new(cg, symbol::UNHANDLED_EXCEPTION, RuntimeReturn::Void)
            .build(labels::LL_THROW_CALL)?;
        cg.mcg.builder.build_unreachable()?;
        return Ok(());
    }
    match function.get_type().get_return_type() {
        None => {
            cg.mcg.builder.build_return(None)?;
        }
        Some(ret_ty) => {
            let undef: BasicValueEnum<'ctx> = match ret_ty {
                inkwell::types::BasicTypeEnum::IntType(t) => t.get_undef().into(),
                inkwell::types::BasicTypeEnum::FloatType(t) => t.get_undef().into(),
                inkwell::types::BasicTypeEnum::PointerType(t) => t.const_null().into(),
                inkwell::types::BasicTypeEnum::ArrayType(t) => t.get_undef().into(),
                inkwell::types::BasicTypeEnum::StructType(t) => t.get_undef().into(),
                inkwell::types::BasicTypeEnum::VectorType(t) => t.get_undef().into(),
                inkwell::types::BasicTypeEnum::ScalableVectorType(t) => t.get_undef().into(),
            };
            cg.mcg.builder.build_return(Some(&undef))?;
        }
    }
    Ok(())
}

/// Emit the standard cleanup chain (synchronized unlocks, defers,
/// arena reset) followed by `emit_unwind_terminator`. Used by the
/// post-call polling check when no try-scope is active.
pub(super) fn emit_unwind_propagation<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    unwind_chain::run(cg)?;
    emit_unwind_terminator(cg)
}

/// Re-throw the exception currently held in the dispatch slots.
/// Used by the "no catch matched" tail of the dispatch chain. If
/// an enclosing try-scope is still on the stack, propagate the
/// exception (write the value + id into the outer slots, branch to
/// the outer dispatch). Otherwise emit the runtime abort.
///
/// On the propagation path (no outer try) the cleanup chain
/// (`emit_pending_cleanups` + `flush_pending_defers` +
/// `emit_arena_reset_if_used`) fires here: the originating throw
/// only emitted the cleanups *above* its own try-scope depth, so
/// any `synchronized` englobing the rethrown try is still pending
/// and would otherwise leak. The runtime abort below never returns,
/// so this is also the last chance to honour `defer free(p);`-style
/// cleanups before the frame is unwound.
pub(super) fn rethrow_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: PointerValue<'ctx>,
    class_id: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    if let Some(outer) = cg.state.scopes.try_catch_stack.last().copied() {
        // Cleanups registered between the outer try and the
        // current rethrow site are leaving their scope — emit
        // them so the catch handler in the outer try sees a
        // consistent state. (Cleanups englobing the outer try
        // remain pending; same reasoning as the lower_throw path.)
        cg.emit_cleanups_above_depth(outer.cleanup_depth)?;
        return outer.store_and_branch(cg, value, class_id);
    }
    // Propagation path. Stash via `__axle_throw` then run the
    // standard cleanup chain + unwind terminator. For `main` this
    // is `axle_unhandled_exception + unreachable`; for any other
    // function it is `return undef` so the caller's polling check
    // picks the exception up frame by frame.
    unwind_chain::run(cg)?;
    let i32_ty = cg.context.i32_type();
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(value)
        .arg(
            inkwell::values::BasicMetadataValueEnum::IntValue(class_id),
            inkwell::types::BasicMetadataTypeEnum::IntType(i32_ty),
        )
        .build(labels::LL_THROW_CALL)?;
    emit_unwind_terminator(cg)
}
