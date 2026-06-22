//! Try-body lowering, dispatch chain, catch-handler bodies, and the
//! rethrow tail when no catch matches.

use super::try_layout::TryCatchLayout;
use super::unwind::rethrow_exception;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::TryScope;
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirBlock, HirCatchClause, TypeId};
use inkwell::values::IntValue;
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
    cg.branch_if_live(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    Ok(())
}

/// Phase 3 — emit the dispatch chain at `dispatch_bb`. Loads the
/// stored class id once, then chains an `i32 == expected` compare
/// per catch clause, branching to the matching handler or the
/// next test. After the loop, the builder sits on the "no match"
/// block (which the rethrow tail consumes).
pub(super) fn emit_dispatch_chain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    function: inkwell::values::FunctionValue<'ctx>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type();
    cg.mcg.builder.position_at_end(layout.dispatch_bb);
    // No catches: route the dispatch entry directly to the rethrow
    // tail so the rethrow_bb is reachable in the CFG. The class load
    // below is only needed to compare against catch ids, so it sits
    // after this early return — an empty chain emits no dead load.
    if catches.is_empty() {
        cg.mcg
            .builder
            .build_unconditional_branch(layout.rethrow_bb)?;
        cg.mcg.builder.position_at_end(layout.rethrow_bb);
        return Ok(());
    }
    let class_val = cg
        .mcg
        .builder
        .build_load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?
        .into_int_value();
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
                cg.hir
                    .catch_closure(TypeId::new(expected_id))
                    .iter()
                    .map(|t| t.0),
            );
        }
        let next_bb = if i + 1 < catches.len() {
            cg.context
                .append_basic_block(function, &labels::ll_try_dispatch_next(i))
        } else {
            layout.rethrow_bb
        };
        let cond = match_any_id(cg, class_val, &ids, i)?;
        cg.mcg
            .builder
            .build_conditional_branch(cond, layout.handler_bbs[i], next_bb)?;
        cg.mcg.builder.position_at_end(next_bb);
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
        let cmp = cg.mcg.builder.build_int_compare(
            IntPredicate::EQ,
            class_val,
            i32_ty.const_int(*id as u64, false),
            &labels::ll_try_dispatch_cmp_sub(dispatch_idx, j),
        )?;
        acc = Some(match acc {
            None => cmp,
            Some(prev) => {
                cg.mcg
                    .builder
                    .build_or(prev, cmp, &labels::ll_try_dispatch_or(dispatch_idx, j))?
            }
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
    cg.mcg.builder.position_at_end(layout.rethrow_bb);
    if let Some(fb) = finally {
        crate::hir_codegen::dispatch_stmt::lower_block(cg, fb)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
    }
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
pub(super) fn emit_catch_handlers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    for (i, catch) in catches.iter().enumerate() {
        cg.mcg.builder.position_at_end(layout.handler_bbs[i]);
        // Every exception type lowers to the same opaque pointer, so the
        // binding alloca uses the first union member as the representative.
        let catch_ty = cg.mcg.type_mapper.map(&catch.exception_types[0])?;
        let var_alloca = cg.build_entry_alloca(catch_ty, &catch.variable_name)?;
        let bound =
            cg.mcg
                .builder
                .build_load(ptr_ty, layout.value_slot, labels::LL_TRY_VALUE_LOAD)?;
        cg.mcg.builder.build_store(var_alloca, bound)?;
        cg.state
            .bindings
            .locals
            .insert(catch.variable.0, LocalSlot::Alloca(var_alloca));
        crate::hir_codegen::dispatch_stmt::lower_block(cg, &catch.body)?;
        // A catch that completes normally routes through `finally_bb`
        // (run the finally, then branch to `exit_bb`) when present.
        cg.branch_if_live(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    }
    Ok(())
}
