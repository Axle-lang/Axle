//! Try-body lowering, dispatch chain, catch-handler bodies, and the
//! rethrow tail when no catch matches.

use super::super::ctx::TryScope;
use super::super::ProgramCodegen;
use super::try_layout::TryCatchLayout;
use super::unwind::rethrow_exception;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirCatchClause};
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
    cg.state.scopes.try_catch_stack.push(TryScope {
        value_slot: layout.value_slot,
        class_slot: layout.class_slot,
        dispatch_bb: layout.dispatch_bb,
        cleanup_depth,
    });
    let body_result = super::super::dispatch_stmt::lower_block(cg, try_block);
    cg.state.scopes.try_catch_stack.pop();
    body_result?;
    cg.branch_if_live(layout.exit_bb)?;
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
    let class_val = cg
        .mcg
        .builder
        .build_load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?
        .into_int_value();
    // No catches: route the dispatch entry directly to the rethrow
    // tail so the rethrow_bb is reachable in the CFG.
    if catches.is_empty() {
        cg.mcg
            .builder
            .build_unconditional_branch(layout.rethrow_bb)?;
        cg.mcg.builder.position_at_end(layout.rethrow_bb);
        return Ok(());
    }
    for (i, catch) in catches.iter().enumerate() {
        // Sema is contracted to reject non-class catch types — a
        // `continue` here would orphan `handler_bbs[i]` in the CFG
        // and the LLVM verifier would reject the module. Surface
        // the breach as an Internal error instead.
        let Some(expected_id) = super::static_class_id(&catch.exception_type) else {
            return Err(internal_err(msg::CATCH_NON_CLASS_TYPE.to_string()));
        };
        let next_bb = if i + 1 < catches.len() {
            cg.context
                .append_basic_block(function, &labels::ll_try_dispatch_next(i))
        } else {
            layout.rethrow_bb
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
pub(super) fn emit_rethrow_tail<'ctx, 'hir>(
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
pub(super) fn emit_catch_handlers<'ctx, 'hir>(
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
        cg.state.bindings.locals.insert(
            catch.variable.0,
            super::super::slot::LocalSlot::Alloca(var_alloca),
        );
        super::super::dispatch_stmt::lower_block(cg, &catch.body)?;
        cg.branch_if_live(layout.exit_bb)?;
    }
    Ok(())
}
