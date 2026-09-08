//! Try-body lowering, dispatch chain, catch-handler bodies, and the
//! rethrow tail when no catch matches.

use super::try_layout::TryCatchLayout;
use super::unwind::rethrow_exception;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::TryScope;
use crate::hir_codegen::read;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, Addr};
use axle_common::abi::symbol;
use axle_hir::{HirBlock, HirCatchClause, TypeId};
use inkwell::values::BasicValueEnum;
use inkwell::values::FunctionValue;
use inkwell::values::{IntValue, PointerValue};
use inkwell::IntPredicate;

/// Phase 2 — push the try-scope, lower the body, pop, and bridge
/// the no-exception fall-through to `exit_bb`. Throws inside the
/// body branch to `dispatch_bb` via the scope on the stack.
pub(super) fn emit_try_body_with_scope<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    try_block: &HirBlock,
) -> Result<(), CodegenError> {
    let cleanup_depth = cg.current_cleanup_depth();
    let finally_depth = cg.current_finally_depth();
    cg.state.scopes.try_catch_stack.push(TryScope {
        value_slot: layout.value_slot,
        class_slot: layout.class_slot,
        dispatch_bb: layout.dispatch_bb,
        cleanup_depth,
        finally_depth,
    });
    let body_result = crate::hir_codegen::dispatch_stmt::lower_block(cg, try_block);
    cg.state.scopes.try_catch_stack.pop();
    body_result?;
    // Normal try-body completion routes through `finally_bb` (run the
    // finally, then branch to `exit_bb`) when a `finally` is present.
    cg.ir()
        .branch_to(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    Ok(())
}

/// Phase 3 — emit the dispatch chain at `dispatch_bb`. Loads the
/// stored class id once, then chains an `i32 == expected` compare
/// per catch clause, branching to the matching handler or the
/// next test. After the loop, the builder sits on the "no match"
/// block (which the rethrow tail consumes).
pub(super) fn emit_dispatch_chain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    function: FunctionValue<'ctx>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type();
    cg.ir().position(layout.dispatch_bb);
    // No catches: route the dispatch entry directly to the rethrow
    // tail so the rethrow_bb is reachable in the CFG. The class load
    // below is only needed to compare against catch ids, so it sits
    // after this early return — an empty chain emits no dead load.
    if catches.is_empty() {
        cg.ir().br(layout.rethrow_bb)?;
        cg.ir().position(layout.rethrow_bb);
        return Ok(());
    }
    let class_val = expect_int(
        cg.ir()
            .load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?,
        "try dispatch class id loads as an i32",
    )?;
    for (i, catch) in catches.iter().enumerate() {
        // Union the subclass id-set of every type in this clause: a
        // multi-catch `X | Y` matches a thrown class in ANY member's
        // closure, so each member contributes its `expected_id` AND
        // its subclasses, mirroring sema's polymorphic exception_check.
        // Sema rejects non-class catch types upstream; a breach here is
        // surfaced as an Internal error rather than orphaning
        // `handler_bbs[i]` in the CFG (which the LLVM verifier rejects).
        let mut ids: Vec<u32> = Vec::new();
        for ty in &catch.exception_types {
            let Some(expected_id) = ty.peel_class_id().map(|t| t.0) else {
                return Err(internal_err(msg::CATCH_NON_CLASS_TYPE.to_string()));
            };
            ids.extend(
                read::class::catch_accepts(cg, TypeId::new(expected_id))
                    .iter()
                    .map(|t| t.0),
            );
        }
        let next_bb = if i + 1 < catches.len() {
            cg.ir()
                .append_in(function, &labels::ll_try_dispatch_next(i))
        } else {
            layout.rethrow_bb
        };
        let cond = match_any_id(cg, class_val, &ids, i)?;
        cg.ir().cond_br(cond, layout.handler_bbs[i], next_bb)?;
        cg.ir().position(next_bb);
    }
    Ok(())
}

/// Emit `class_val == ids[0] || class_val == ids[1] || …` as a chain
/// of `icmp eq` reduced with `or`. `ids` must be non-empty —
/// `HirProgram::catch_closure` guarantees this (it seeds with `expected`).
/// `dispatch_idx` is the enclosing catch's position; it's threaded
/// into the label namespace so a try with multiple catches doesn't
/// produce IR-name collisions across the chain.
fn match_any_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_val: IntValue<'ctx>,
    ids: &[u32],
    dispatch_idx: usize,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let mut acc: Option<IntValue<'ctx>> = None;
    for (j, id) in ids.iter().enumerate() {
        let cmp = cg.ir().int_compare(
            IntPredicate::EQ,
            class_val,
            cg.ir().const_exact(i32_ty, i128::from(*id))?,
            &labels::ll_try_dispatch_cmp_sub(dispatch_idx, j),
        )?;
        acc = Some(match acc {
            None => cmp,
            Some(prev) => cg
                .ir()
                .or(prev, cmp, &labels::ll_try_dispatch_or(dispatch_idx, j))?,
        });
    }
    acc.ok_or_else(|| internal_err(msg::CATCH_CLOSURE_EMPTY.to_string()))
}

/// Phase 4a — the "no catch matched" tail. Positions on the rethrow
/// block, runs the `finally` body inline (the pending exception is
/// held in the slots, so it survives), then reloads the value + class
/// slots and propagates to an outer try-scope if present, else
/// `__axle_throw + unreachable`. A `finally` that terminates the block
/// (its own `return` / `throw`) supersedes the in-flight exception.
pub(super) fn emit_rethrow_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    finally: Option<&HirBlock>,
) -> Result<(), CodegenError> {
    cg.ir().position(layout.rethrow_bb);
    if let Some(fb) = finally {
        crate::hir_codegen::dispatch_stmt::lower_block(cg, fb)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
    }
    let ptr_ty = cg.opaque_ptr_type();
    let i32_ty = cg.context.i32_type();
    let value = expect_ptr(
        cg.ir()
            .load(ptr_ty, layout.value_slot, labels::LL_TRY_VALUE_LOAD)?,
        "rethrow exception value loads as a pointer",
    )?;
    let class_id = expect_int(
        cg.ir()
            .load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?,
        "rethrow exception class id loads as an i32",
    )?;
    rethrow_exception(cg, value, class_id)
}

/// Phase 4b — for each catch clause: bind its variable to the
/// loaded exception pointer, lower its body, then branch to
/// `exit_bb` unless the body already terminated.
pub(super) fn emit_catch_handlers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    for (i, catch) in catches.iter().enumerate() {
        cg.ir().position(layout.handler_bbs[i]);
        let bound = cg
            .ir()
            .load(ptr_ty, layout.value_slot, labels::LL_TRY_VALUE_LOAD)?;
        bind_caught_exception(cg, catch, bound)?;
        crate::hir_codegen::dispatch_stmt::lower_block(cg, &catch.body)?;
        // Catch-binding drop glue: the handler is the single owner of the
        // caught exception object. Free it here under two conditions, both
        // read off sema-stamped / structural facts (CONV-001):
        //  * `binding_owned` — sema proved the caught pointer does not escape
        //    the handler (it is never aliased into storage that outlives the
        //    catch). When it can escape, freeing here would dangle that alias,
        //    so the object is deliberately leaked (safe) instead.
        //  * the block is still live — a `throw e` rethrow or an abrupt exit
        //    (`return` / `break` / `continue`) already terminated it and handed
        //    the object to its next owner (the outer catch / propagation edge),
        //    so freeing there would double-free.
        if catch.binding_owned && !cg.current_block_is_terminated() {
            emit_caught_exception_free(cg, catch, layout.value_slot)?;
        }
        // A catch that completes normally routes through `finally_bb`
        // (run the finally, then branch to `exit_bb`) when present.
        cg.ir()
            .branch_to(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    }
    Ok(())
}

/// Free the caught exception object at a handler's normal-completion edge —
/// the catch binding is its single owner (see [`emit_catch_handlers`]). Reads
/// the canonical exception pointer from the **same storage the binding lives
/// in** (mirroring [`bind_caught_exception`]): a sync handler's `value_slot`
/// alloca, or an async handler's coroutine-frame field — the per-invocation
/// `value_slot` alloca does not survive a suspension inside the handler, so an
/// async catch that awaited must reload from the frame. The pointer is handed
/// to the runtime `axle_exception_free`, which is null- and
/// native-placeholder-safe, so a non-class throw or a cross-call stdlib
/// (native-placeholder) catch frees nothing.
fn emit_caught_exception_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    catch: &HirCatchClause,
    value_slot: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let raw = match catch.frame_field {
        Some(field_idx) => {
            let (frame_ty, frame_ptr) = cg.current_async_frame()?;
            let slot = cg.ir().struct_gep(
                frame_ty,
                frame_ptr,
                field_idx,
                &labels::ll_field_gep(field_idx),
            )?;
            cg.ir().load(ptr_ty, slot, labels::LL_TRY_VALUE_LOAD)?
        }
        None => cg
            .ir()
            .load(ptr_ty, value_slot, labels::LL_TRY_VALUE_LOAD)?,
    };
    let obj = expect_ptr(raw, "caught exception value loads as a pointer")?;
    RuntimeCall::new(cg, symbol::EXCEPTION_FREE, RuntimeReturn::Void)
        .arg_ptr(obj)
        .build(labels::LL_EXCEPTION_FREE_CALL)?;
    Ok(())
}

/// Store the caught exception pointer into the catch binding's storage.
///
/// Sync function: an entry-block alloca registered in `bindings.locals`,
/// which every `Local(catch.variable)` read resolves through. Async fn:
/// `async_lowering` promoted the binding to a coroutine-frame field and
/// rewrote its reads to `frame.field#idx`, stamping that index on
/// `catch.frame_field`; store there so a resume across a suspension inside
/// the handler still observes the exception (a per-invocation alloca would
/// not survive the re-entry, and its reads would address an unwritten
/// frame slot — a segfault on the first field access).
fn bind_caught_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    catch: &HirCatchClause,
    bound: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    match catch.frame_field {
        Some(field_idx) => {
            let (frame_ty, frame_ptr) = cg.current_async_frame()?;
            let slot = cg.ir().struct_gep(
                frame_ty,
                frame_ptr,
                field_idx,
                &labels::ll_field_gep(field_idx),
            )?;
            cg.ir().store(slot, bound)?;
        }
        None => {
            // Every exception type lowers to the same opaque pointer, so the
            // binding alloca uses the first union member as the representative.
            let catch_ty = cg.mcg.type_mapper.map(&catch.exception_types[0])?;
            let var_addr = Addr::assume(
                cg.build_entry_alloca(catch_ty, &catch.variable_name)?,
                catch_ty,
            );
            cg.ir().store_at(var_addr, bound)?;
            cg.state
                .bindings
                .locals
                .insert(catch.variable.0, LocalSlot::Alloca(var_addr));
        }
    }
    Ok(())
}
