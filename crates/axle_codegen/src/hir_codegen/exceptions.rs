//! Exception-related statement lowering — `throw` and `try/catch`.
//!
//! Audit W5.1 ships a compile-time matching MVP. **Direct** throws
//! inside a `try { … }` body are caught by class-id comparison —
//! no LLVM `invoke` / `landingpad`, no RTTI, no stack unwinding.
//! Throws that escape via a function call still abort through
//! `__axle_throw`. The full LLVM-EH path is the audit's Wave 5
//! follow-up tracked in `roadmap/remaining.md`.
//!
//! Lowering shape:
//!
//! - **throw** outside a try-scope → `__axle_throw(ptr)` +
//!   `unreachable` (legacy abort).
//! - **throw** inside a try-scope → store the exception pointer +
//!   its static class id into the scope's allocas, branch to the
//!   scope's dispatch BB. Compile-time only — the throw site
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
    emit_throw(cg, ptr, class_id)
}

/// Emit a throw given the pointer payload + statically-known class
/// id. Routes through the innermost `TryScope` if one is active,
/// else falls through to the runtime abort.
fn emit_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    if let Some(scope) = cg.state.try_catch_stack.last().copied() {
        // Persist the value + class id, then branch into the
        // dispatch chain. The chain handles the matching.
        cg.builder.build_store(scope.value_slot, ptr)?;
        let class_const = cg
            .context
            .i32_type()
            .const_int(class_id.unwrap_or(u32::MAX) as u64, false);
        cg.builder.build_store(scope.class_slot, class_const)?;
        cg.builder.build_unconditional_branch(scope.dispatch_bb)?;
        return Ok(());
    }
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_THROW_CALL)?;
    cg.builder.build_unreachable()?;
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

    // Allocate the per-scope slots in the entry block so they
    // survive across the dispatch BBs without re-creating them
    // every iteration of an enclosing loop.
    let ptr_ty = cg.opaque_ptr_type();
    let i32_ty = cg.context.i32_type();
    let value_slot = cg.build_entry_alloca(ptr_ty.as_basic_type_enum(), labels::LL_TRY_VALUE)?;
    let class_slot = cg.build_entry_alloca(i32_ty.as_basic_type_enum(), labels::LL_TRY_CLASS)?;

    let dispatch_bb = cg
        .context
        .append_basic_block(function, labels::LL_TRY_DISPATCH);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_TRY_EXIT);
    let mut handler_bbs = Vec::with_capacity(catches.len());
    for i in 0..catches.len() {
        handler_bbs.push(
            cg.context
                .append_basic_block(function, &labels::ll_try_handler(i)),
        );
    }

    // Push the scope, lower the try body, then pop. Throws inside
    // the body see the scope and route to dispatch_bb.
    cg.state.try_catch_stack.push(TryScope {
        value_slot,
        class_slot,
        dispatch_bb,
    });
    let body_result = super::stmt::lower_block(cg, try_block);
    cg.state.try_catch_stack.pop();
    body_result?;

    // No-exception fall-through: jump to exit. If the body already
    // terminated (returned, threw via outer scope, etc.), skip.
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(exit_bb)?;
    }

    // Build the dispatch chain at `dispatch_bb`.
    cg.builder.position_at_end(dispatch_bb);
    let class_val = cg
        .builder
        .build_load(i32_ty, class_slot, labels::LL_TRY_CLASS_LOAD)?
        .into_int_value();
    for (i, catch) in catches.iter().enumerate() {
        let expected_id = match static_class_id(&catch.exception_type) {
            Some(id) => id,
            None => continue, // skip catches with non-class types
        };
        let next_bb = if i + 1 < catches.len() {
            cg.context
                .append_basic_block(function, &labels::ll_try_dispatch_next(i))
        } else {
            // Last catch — "no match" goes to a re-throw block.
            cg.context
                .append_basic_block(function, labels::LL_TRY_RETHROW)
        };
        let expected_const = i32_ty.const_int(expected_id as u64, false);
        let cond = cg.builder.build_int_compare(
            IntPredicate::EQ,
            class_val,
            expected_const,
            &labels::ll_try_dispatch_cmp(i),
        )?;
        cg.builder
            .build_conditional_branch(cond, handler_bbs[i], next_bb)?;
        cg.builder.position_at_end(next_bb);
    }

    // The "no match" position is now the current block. Re-throw
    // the exception — propagate to an outer try if present, else
    // abort.
    let value = cg
        .builder
        .build_load(ptr_ty, value_slot, labels::LL_TRY_VALUE_LOAD)?
        .into_pointer_value();
    let class_id_at_rethrow = {
        // Keep the class id we stored so propagation preserves it.
        // Read it back from the slot — the static type isn't
        // available at the rethrow point.
        cg.builder
            .build_load(i32_ty, class_slot, labels::LL_TRY_CLASS_LOAD)?
            .into_int_value()
    };
    rethrow_exception(cg, value, class_id_at_rethrow)?;

    // Each handler: bind catch variable to the loaded value, lower
    // the body, branch to exit_bb.
    for (i, catch) in catches.iter().enumerate() {
        cg.builder.position_at_end(handler_bbs[i]);
        // Bind the catch variable.
        let catch_ty = cg.type_mapper.map(&catch.exception_type)?;
        let var_alloca = cg.build_entry_alloca(catch_ty, &catch.variable_name)?;
        let bound = cg
            .builder
            .build_load(ptr_ty, value_slot, labels::LL_TRY_VALUE_LOAD)?;
        cg.builder.build_store(var_alloca, bound)?;
        cg.state.locals.insert(catch.variable.0, var_alloca);
        super::stmt::lower_block(cg, &catch.body)?;
        if !cg.current_block_is_terminated() {
            cg.builder.build_unconditional_branch(exit_bb)?;
        }
    }

    // Resume at exit_bb.
    cg.builder.position_at_end(exit_bb);
    Ok(())
}

/// Re-throw the exception currently held in the dispatch slots.
/// Used by the "no catch matched" tail of the dispatch chain. If
/// an enclosing try-scope is still on the stack, propagate the
/// exception (write the value + id into the outer slots, branch to
/// the outer dispatch). Otherwise emit the runtime abort.
fn rethrow_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: PointerValue<'ctx>,
    class_id: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    if let Some(outer) = cg.state.try_catch_stack.last().copied() {
        cg.builder.build_store(outer.value_slot, value)?;
        cg.builder.build_store(outer.class_slot, class_id)?;
        cg.builder.build_unconditional_branch(outer.dispatch_bb)?;
        return Ok(());
    }
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(value)
        .build(labels::LL_THROW_CALL)?;
    cg.builder.build_unreachable()?;
    Ok(())
}
