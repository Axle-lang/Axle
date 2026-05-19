//! `throw expr;` statement lowering.

use super::super::ctx::cleanup::unwind_chain;
use super::super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::super::ProgramCodegen;
use super::unwind::emit_unwind_terminator;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirExpr;
use inkwell::values::{BasicValueEnum, PointerValue};

pub(in crate::hir_codegen) fn lower_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(value)?;
    let ptr = match v {
        BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(internal_err(msg::throw_operand_not_pointer(
                other.get_type(),
            )));
        }
    };
    let class_id = super::static_class_id(&value.ty);

    if let Some(scope) = cg.state.scopes.try_catch_stack.last().copied() {
        // ── Try-scope dispatch path ──────────────────────────────
        // Control stays in the same function; the dispatch BB
        // takes over. Defers and the arena reset must NOT fire
        // here — the enclosing `try` englobes them, and the
        // arena is only torn down at function exit. This mirrors
        // how `lower_block` handles a `break` (control flows out
        // of a child scope without quitting the function).
        //
        // Emit only the cleanups pushed *inside* the try body
        // (above the try's snapshot depth). Cleanups from
        // `synchronized` blocks englobing the try fire on their
        // own normal-fall-through or on a later function-leaving
        // unwind — emitting them here would cause a double-unlock
        // when control eventually exits the synchronized scope.
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        let class_const = cg
            .context
            .i32_type()
            .const_int(class_id.unwrap_or(u32::MAX) as u64, false);
        return scope.store_and_branch(cg, ptr, class_const);
    }

    // ── Abort path ───────────────────────────────────────────────
    // The runtime never returns. Flush cleanups + defers and
    // reset the arena before the call, mirroring `lower_return`
    // so a `defer free(p);` reliably fires before the program
    // aborts. Without this, an uncaught throw silently skips
    // `free(p)` even though the source-level expectation matches
    // a `return`.
    unwind_chain::run(cg)?;
    emit_runtime_throw(cg, ptr, class_id)
}

/// Stash `(ptr, class_id)` into the runtime thread-local slots via
/// `__axle_throw`. Non-terminal — returns normally so the caller
/// chains its own propagation/abort terminator (`emit_unwind_terminator`).
pub(super) fn emit_runtime_stash<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type();
    let class_const = i32_ty.const_int(class_id.unwrap_or(u32::MAX) as u64, false);
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .arg(
            inkwell::values::BasicMetadataValueEnum::IntValue(class_const),
            inkwell::types::BasicMetadataTypeEnum::IntType(i32_ty),
        )
        .build(labels::LL_THROW_CALL)?;
    Ok(())
}

/// Stash via `__axle_throw` and emit the matching abort terminator
/// (`axle_unhandled_exception` + `unreachable`). Used when the throw
/// has no enclosing try-scope to land in — cleanups must be flushed
/// by the caller before invoking this.
pub(super) fn emit_runtime_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    emit_runtime_stash(cg, ptr, class_id)?;
    emit_unwind_terminator(cg)
}
