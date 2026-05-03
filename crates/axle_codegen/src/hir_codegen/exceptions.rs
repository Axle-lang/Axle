//! Exception-related statement lowering — `throw` and `try/catch`.
//!
//! **Direct** throws inside a `try { … }` body are caught by
//! compile-time class-id comparison — no LLVM `invoke` /
//! `landingpad`, no RTTI, no stack unwinding. Throws that escape
//! via a function call are stashed in a thread-local by
//! `__axle_throw(ptr, class_id)` (which now returns normally) and
//! will be picked up by codegen-emitted `axle_has_exception()`
//! polling once that lowering lands. Until then, the function-call
//! escape path chains into `axle_unhandled_exception()` (`-> !`)
//! so the user-visible behaviour (uncaught throw → exit 1) is
//! preserved.
//!
//! LLVM-native EH (`invoke` / `landingpad`) is blocked by inkwell's
//! lack of MSVC SEH funclet primitives (`build_catch_pad` /
//! `build_catch_switch`) — the polling model is the cross-platform
//! workaround tracked in `.claude/roadmap/remaining.md`
//! "Priority 1 — Real TryCatch".
//!
//! Lowering shape:
//!
//! - **throw** outside a try-scope → `__axle_throw(ptr, class_id)`,
//!   then `axle_unhandled_exception()` + `unreachable`. Same
//!   observable behaviour as before.
//! - **throw** inside a try-scope → store the exception pointer
//!   and its static class id into the scope's allocas, branch to
//!   the scope's dispatch BB. Compile-time only — the throw site
//!   knows its operand's static type.
//! - **try { B } catch (T1 e1) { H1 } catch (T2 e2) { H2 }** →
//!   1. Allocate `value_slot` (i8*) + `class_slot` (i32) in entry
//!      block.
//!   2. Append `dispatch_bb` + one `handler_bb_n` per catch +
//!      `exit_bb`.
//!   3. Push the scope, lower B; if B doesn't terminate, branch
//!      to `exit_bb` (no exception path).
//!   4. Pop the scope. Emit the dispatch chain at `dispatch_bb`:
//!      load class_slot, compare against each catch's expected
//!      `TypeId.0`, branch to matching handler or to next test.
//!   5. Last "no match" tail: re-throw — if an enclosing
//!      try-scope is still on the stack, propagate to it; else
//!      `__axle_throw(value) + unreachable`.
//!   6. Each handler binds the catch variable to the loaded
//!      value, lowers its body, branches to `exit_bb`.
//!   7. Resume at `exit_bb`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use super::TryScope;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirBlock, HirCatchClause, HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::IntPredicate;

pub(super) fn throw_stmt<'ctx, 'hir>(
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
    let class_id = static_class_id(&value.ty);

    if let Some(scope) = cg.state.try_catch_stack.last().copied() {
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
        return route_throw_to_try_scope(cg, scope, ptr, class_id);
    }

    // ── Abort path ───────────────────────────────────────────────
    // The runtime never returns. Flush cleanups + defers and
    // reset the arena before the call, mirroring `lower_return`
    // so a `defer free(p);` reliably fires before the program
    // aborts. Without this, an uncaught throw silently skips
    // `free(p)` even though the source-level expectation matches
    // a `return`.
    cg.emit_pending_cleanups()?;
    cg.flush_pending_defers()?;
    super::functions::emit_arena_reset_if_used(cg)?;
    emit_runtime_throw(cg, ptr, class_id)
}

/// Try-scope path: persist the value + class id into the scope's
/// allocas, then branch to the dispatch chain. Compile-time
/// matching only — the dispatch chain compares `class_id` against
/// each catch's expected `TypeId.0`.
fn route_throw_to_try_scope<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scope: TryScope<'ctx>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    cg.mcg.builder.build_store(scope.value_slot, ptr)?;
    let class_const = cg
        .context
        .i32_type()
        .const_int(class_id.unwrap_or(u32::MAX) as u64, false);
    cg.mcg.builder.build_store(scope.class_slot, class_const)?;
    cg.mcg
        .builder
        .build_unconditional_branch(scope.dispatch_bb)?;
    Ok(())
}

/// Stash `(ptr, class_id)` into the runtime thread-local slots via
/// `__axle_throw`. Non-terminal — returns normally so the caller
/// chains its own propagation/abort terminator (`emit_unwind_terminator`).
fn emit_runtime_stash<'ctx, 'hir>(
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
/// (`axle_unhandled_exception` + `unreachable`). The legacy "throw
/// outside any try-scope" path; cleanups must be flushed by the
/// caller.
fn emit_runtime_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    emit_runtime_stash(cg, ptr, class_id)?;
    emit_unwind_terminator(cg)
}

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
pub(super) fn emit_unwind_terminator<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let name = function.get_name().to_str().unwrap_or("");
    if name == axle_common::abi::fn_name::MAIN {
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
fn emit_unwind_propagation<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    cg.emit_pending_cleanups()?;
    cg.flush_pending_defers()?;
    super::functions::emit_arena_reset_if_used(cg)?;
    emit_unwind_terminator(cg)
}

/// Emit the post-call exception-polling check. Inserted by
/// `lower_llvm_call` after every user-function call — checks
/// `axle_has_exception()`; on hit, either routes into the current
/// try-scope's dispatch BB (loading ptr + class_id from the runtime
/// thread-locals) or runs the propagation chain (cleanups + return
/// undef OR `axle_unhandled_exception` for `main`).
///
/// The hot path (no exception) becomes a single load + zero-branch
/// LLVM should fold across consecutive call sites once
/// `axle_has_exception` is annotated as `readonly` (TODO).
pub(super) fn emit_post_call_unwind_check<'ctx, 'hir>(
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
    .ok_or_else(|| internal_err("axle_has_exception returned no value"))?
    .into_int_value();

    let unwind_bb = cg
        .context
        .append_basic_block(function, labels::LL_POST_CALL_UNWIND);
    let normal_bb = cg
        .context
        .append_basic_block(function, labels::LL_POST_CALL_CONT);
    cg.mcg
        .builder
        .build_conditional_branch(has_exc, unwind_bb, normal_bb)?;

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
        // scope normally. (Audit AUDIT_MAINTENANCE_AXLE_v2.md
        // §13.2.1 / §2.2.)
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        // Read class_id (non-clearing) BEFORE take_exception (which
        // clears both slots). Then store both into the try-scope's
        // dispatch allocas and branch — same shape as a direct
        // in-scope throw via `route_throw_to_try_scope`.
        let class_val = RuntimeCall::new(
            cg,
            symbol::CURRENT_EXCEPTION_CLASS_ID,
            RuntimeReturn::Basic(i32_ty.into()),
        )
        .build(labels::LL_THROW_CALL)?
        .ok_or_else(|| internal_err("axle_current_exception_class_id returned no value"))?
        .into_int_value();
        let ptr_val = RuntimeCall::new(
            cg,
            symbol::TAKE_EXCEPTION,
            RuntimeReturn::Basic(ptr_ty.into()),
        )
        .build(labels::LL_THROW_CALL)?
        .ok_or_else(|| internal_err("axle_take_exception returned no value"))?
        .into_pointer_value();
        cg.mcg.builder.build_store(scope.value_slot, ptr_val)?;
        cg.mcg.builder.build_store(scope.class_slot, class_val)?;
        cg.mcg
            .builder
            .build_unconditional_branch(scope.dispatch_bb)?;
    } else {
        emit_unwind_propagation(cg)?;
    }

    // Continue normal control flow.
    cg.mcg.builder.position_at_end(normal_bb);
    Ok(())
}

/// Extract the user `TypeId.0` from a thrown value's HIR type.
/// Returns `None` for non-class throws (the abort path doesn't
/// need a class id, and the dispatch chain treats `u32::MAX` as
/// "doesn't match any catch").
fn static_class_id(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::User(id) => Some(id.0),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Nullable(inner) => static_class_id(inner),
        _ => None,
    }
}

pub(super) fn try_catch_stmt<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    try_block: &HirBlock,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let layout = TryCatchLayout::allocate(cg, function, catches.len())?;

    emit_try_body_with_scope(cg, &layout, try_block)?;
    emit_dispatch_chain(cg, function, &layout, catches)?;
    emit_rethrow_tail(cg, &layout)?;
    emit_catch_handlers(cg, &layout, catches)?;

    cg.mcg.builder.position_at_end(layout.exit_bb);
    Ok(())
}

/// Allocas + basic blocks owned by a single `try { … } catch …` site.
/// Allocated up front in `try_catch_stmt` and threaded through the
/// four lowering phases so each one can stay focused on its own
/// responsibility.
struct TryCatchLayout<'ctx> {
    /// `i8*` slot holding the thrown exception's pointer payload.
    /// Read by handlers + the rethrow tail.
    value_slot: PointerValue<'ctx>,
    /// `i32` slot holding the thrown exception's static `TypeId.0`.
    /// Read by the dispatch chain to pick a handler.
    class_slot: PointerValue<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    dispatch_bb: inkwell::basic_block::BasicBlock<'ctx>,
    /// Common merge point — fall-through path of the try body and
    /// the tail of every handler land here.
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
    /// One entry per catch clause.
    handler_bbs: Vec<inkwell::basic_block::BasicBlock<'ctx>>,
}

impl<'ctx> TryCatchLayout<'ctx> {
    /// Phase 1 — allocate the value/class slots in the entry block
    /// (so they survive across the dispatch BBs even when nested
    /// inside a loop) and append the dispatch / exit / handler
    /// blocks at the function's tail.
    fn allocate<'hir>(
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        function: inkwell::values::FunctionValue<'ctx>,
        n_catches: usize,
    ) -> Result<Self, CodegenError> {
        let ptr_ty = cg.opaque_ptr_type();
        let i32_ty = cg.context.i32_type();
        let value_slot =
            cg.build_entry_alloca(ptr_ty.as_basic_type_enum(), labels::LL_TRY_VALUE)?;
        let class_slot =
            cg.build_entry_alloca(i32_ty.as_basic_type_enum(), labels::LL_TRY_CLASS)?;
        let dispatch_bb = cg
            .context
            .append_basic_block(function, labels::LL_TRY_DISPATCH);
        let exit_bb = cg.context.append_basic_block(function, labels::LL_TRY_EXIT);
        let mut handler_bbs = Vec::with_capacity(n_catches);
        for i in 0..n_catches {
            handler_bbs.push(
                cg.context
                    .append_basic_block(function, &labels::ll_try_handler(i)),
            );
        }
        Ok(Self {
            value_slot,
            class_slot,
            dispatch_bb,
            exit_bb,
            handler_bbs,
        })
    }
}

/// Phase 2 — push the try-scope, lower the body, pop, and bridge
/// the no-exception fall-through to `exit_bb`. Throws inside the
/// body branch to `dispatch_bb` via the scope on the stack.
fn emit_try_body_with_scope<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    try_block: &HirBlock,
) -> Result<(), CodegenError> {
    let cleanup_depth = cg.current_cleanup_depth();
    cg.state.try_catch_stack.push(TryScope {
        value_slot: layout.value_slot,
        class_slot: layout.class_slot,
        dispatch_bb: layout.dispatch_bb,
        cleanup_depth,
    });
    let body_result = super::stmt::lower_block(cg, try_block);
    cg.state.try_catch_stack.pop();
    body_result?;
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(layout.exit_bb)?;
    }
    Ok(())
}

/// Phase 3 — emit the dispatch chain at `dispatch_bb`. Loads the
/// stored class id once, then chains an `i32 == expected` compare
/// per catch clause, branching to the matching handler or the
/// next test. After the loop, the builder sits on the "no match"
/// block (which the rethrow tail consumes).
fn emit_dispatch_chain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    function: inkwell::values::FunctionValue<'ctx>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type();
    cg.mcg.builder.position_at_end(layout.dispatch_bb);
    let class_val = cg
        .mcg
        .builder
        .build_load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?
        .into_int_value();
    for (i, catch) in catches.iter().enumerate() {
        let Some(expected_id) = static_class_id(&catch.exception_type) else {
            continue; // skip catches with non-class types
        };
        let next_bb = if i + 1 < catches.len() {
            cg.context
                .append_basic_block(function, &labels::ll_try_dispatch_next(i))
        } else {
            cg.context
                .append_basic_block(function, labels::LL_TRY_RETHROW)
        };
        let expected_const = i32_ty.const_int(expected_id as u64, false);
        let cond = cg.mcg.builder.build_int_compare(
            IntPredicate::EQ,
            class_val,
            expected_const,
            &labels::ll_try_dispatch_cmp(i),
        )?;
        cg.mcg
            .builder
            .build_conditional_branch(cond, layout.handler_bbs[i], next_bb)?;
        cg.mcg.builder.position_at_end(next_bb);
    }
    Ok(())
}

/// Phase 4a — sitting on the rethrow block (last `next_bb` from
/// the dispatch chain), reload the value + class slots and
/// propagate to an outer try-scope if present, else
/// `__axle_throw + unreachable`.
fn emit_rethrow_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
) -> Result<(), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let i32_ty = cg.context.i32_type();
    let value = cg
        .mcg
        .builder
        .build_load(ptr_ty, layout.value_slot, labels::LL_TRY_VALUE_LOAD)?
        .into_pointer_value();
    let class_id = cg
        .mcg
        .builder
        .build_load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?
        .into_int_value();
    rethrow_exception(cg, value, class_id)
}

/// Phase 4b — for each catch clause: bind its variable to the
/// loaded exception pointer, lower its body, then branch to
/// `exit_bb` unless the body already terminated.
fn emit_catch_handlers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    for (i, catch) in catches.iter().enumerate() {
        cg.mcg.builder.position_at_end(layout.handler_bbs[i]);
        let catch_ty = cg.mcg.type_mapper.map(&catch.exception_type)?;
        let var_alloca = cg.build_entry_alloca(catch_ty, &catch.variable_name)?;
        let bound =
            cg.mcg
                .builder
                .build_load(ptr_ty, layout.value_slot, labels::LL_TRY_VALUE_LOAD)?;
        cg.mcg.builder.build_store(var_alloca, bound)?;
        cg.state
            .locals
            .insert(catch.variable.0, super::slot::LocalSlot::Alloca(var_alloca));
        super::stmt::lower_block(cg, &catch.body)?;
        if !cg.current_block_is_terminated() {
            cg.mcg.builder.build_unconditional_branch(layout.exit_bb)?;
        }
    }
    Ok(())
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
fn rethrow_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: PointerValue<'ctx>,
    class_id: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    if let Some(outer) = cg.state.try_catch_stack.last().copied() {
        // Cleanups registered between the outer try and the
        // current rethrow site are leaving their scope — emit
        // them so the catch handler in the outer try sees a
        // consistent state. (Cleanups englobing the outer try
        // remain pending; same reasoning as the throw_stmt path.)
        cg.emit_cleanups_above_depth(outer.cleanup_depth)?;
        cg.mcg.builder.build_store(outer.value_slot, value)?;
        cg.mcg.builder.build_store(outer.class_slot, class_id)?;
        cg.mcg
            .builder
            .build_unconditional_branch(outer.dispatch_bb)?;
        return Ok(());
    }
    // Propagation path. Stash via `__axle_throw` then run the
    // standard cleanup chain + unwind terminator. For `main` this
    // is `axle_unhandled_exception + unreachable`; for any other
    // function it is `return undef` so the caller's polling check
    // picks the exception up frame by frame.
    cg.emit_pending_cleanups()?;
    cg.flush_pending_defers()?;
    super::functions::emit_arena_reset_if_used(cg)?;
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
