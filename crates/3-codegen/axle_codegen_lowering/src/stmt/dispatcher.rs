//! HIR statement dispatcher — routes each `HirStmtKind` to its
//! shape-specific lowerer in a sibling module.
//!
//! `lower_block` walks `block.stmts` in source order and dispatches each
//! statement through `lower`. Multi-statement peepholes (`srem` → `abs`) live in
//! `axle_sema_passes::hir_passes::numeric::abs_idiom`, which emits one
//! `Call(Builtin(abs), …)`, so this dispatcher stays a strict
//! one-statement-in / one-shape-out transcriber.

use axle_hir_core::verdict::PointerNullability;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, NestedItemRef};

use super::if_stmt;
use super::{
    break_continue, cleanup, dispatch_expr as expr, drop_enum, exceptions, free_stmt, loops,
    return_stmt, super_call, synchronized, var_decl, ProgramCodegen,
};
use crate::alloc::array_free;
use crate::alloc::free::ArrayHeader;
use crate::closures;
use crate::error::{internal_err, msg, CodegenError};
use crate::mem::reclaim_slot;

/// Lowers a block's statements in order, stopping at the first terminator, then
/// its trailing expression for side effects only.
pub(crate) fn lower_block<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
) -> Result<(), CodegenError> {
    for stmt in &block.stmts {
        lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // The HIR may still carry dead statements; LLVM allows no
            // instruction after a terminator.
            return Ok(());
        }
    }
    // In statement context the trailing expression's value is dropped; the
    // value-producing `HirExprKind::Block` arm is `control::block_expr`.
    if let Some(result) = &block.result {
        expr::lower(cg, result)?;
    }
    Ok(())
}

/// The exhaustive `HirStmtKind` router; it emits no IR itself.
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    stmt: &HirStmt,
) -> Result<(), CodegenError> {
    match &stmt.kind {
        HirStmtKind::Return(opt) => return_stmt::lower_return(cg, opt.as_ref()),
        HirStmtKind::Expression(e) => {
            expr::lower(cg, e)?;
            Ok(())
        }
        HirStmtKind::VariableDecl(v) => var_decl::lower_variable_decl(
            cg,
            var_decl::LocalBinding {
                local: v.local,
                name: &v.name,
                ty: &v.ty,
                init: v.init.as_ref(),
            },
        ),

        HirStmtKind::If(i) => if_stmt::lower_if_stmt(cg, i),

        HirStmtKind::While(w) => loops::lower_while(cg, w),
        HirStmtKind::DoWhile(dw) => loops::lower_do_while(cg, dw),

        HirStmtKind::Break => break_continue::lower_break(cg),
        HirStmtKind::Continue => break_continue::lower_continue(cg),

        HirStmtKind::Block(b) => lower_block(cg, b),
        HirStmtKind::LeaveTry(outside) => exceptions::lower_leave_try(cg, outside),

        HirStmtKind::ForLoop(fl) => loops::lower_for_loop(cg, fl),

        // The iterable-type dispatch lives in `loops::lower_for_of`, exhaustive
        // over `HirType`.
        HirStmtKind::ForOf(fo) => loops::lower_for_of(cg, fo),

        HirStmtKind::Throw(t) => exceptions::lower_throw(cg, t),
        HirStmtKind::Free(e) => free_stmt::lower_free(cg, e),
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup,
        } => array_free::lower_free_array(cg, ptr, element_cleanup),
        HirStmtKind::ReclaimSlot { place, cleanup } => reclaim_slot::lower(cg, place, cleanup),
        HirStmtKind::StringFree(e) => cleanup::lower_string_free(cg, e),
        HirStmtKind::MutexDestroy(e) => cleanup::lower_mutex_destroy(cg, e),
        HirStmtKind::CloseStdlibHandle { handle, teardown } => {
            cleanup::lower_close_stdlib_handle(cg, handle, *teardown)
        }
        HirStmtKind::CancelFutureHandle { handle } => {
            cleanup::lower_cancel_future_handle(cg, handle)
        }
        HirStmtKind::StackDtor { class, ptr } => cleanup::lower_stack_dtor(cg, *class, ptr),
        HirStmtKind::DropOwnedObject {
            class_id,
            ptr,
            nullable,
        } => free_stmt::lower_drop_owned_object(
            cg,
            *class_id,
            ptr,
            PointerNullability::when_proven(!*nullable),
        ),
        HirStmtKind::DropTraitObject {
            trait_id,
            ptr,
            nullable,
        } => free_stmt::lower_drop_trait_object(
            cg,
            *trait_id,
            ptr,
            PointerNullability::when_proven(!*nullable),
        ),
        HirStmtKind::DropArray {
            ptr,
            has_header,
            free_size,
        } => free_stmt::lower_drop_array(cg, ptr, ArrayHeader::from_stamp(*has_header), *free_size),
        HirStmtKind::DropEnumPayload { storage, enum_ty } => {
            drop_enum::lower_drop_enum_payload(cg, *storage, *enum_ty)
        }
        HirStmtKind::DropClosureEnv {
            storage,
            tier,
            field_tys,
            owned_fields,
        } => closures::lower_drop_closure_env(cg, *storage, *tier, field_tys, owned_fields),

        HirStmtKind::TryCatch(try_catch) => exceptions::lower_try_catch(cg, try_catch),
        HirStmtKind::Synchronized(axle_hir::stmt::HirSynchronizedStmt {
            lock,
            body,
            exclusion,
        }) => synchronized::lower_synchronized(cg, lock, body, *exclusion),
        // `hir_passes::drop_insertion` emits the deferred body at every exit of
        // its frame, LIFO with that frame's releases, so the schedule cannot live
        // here. That pass is `PassTier::Lower`: a surviving `Defer` means it did
        // not run.
        HirStmtKind::Defer(_) => Err(internal_err(msg::DEFER_LEAKED_PAST_SEMA)),
        HirStmtKind::SuperCall(sc) => super_call::lower_super_call(cg, sc),
        // Memset / memcpy / memmove idioms recognised by sema's `array_idioms`.
        HirStmtKind::ArrayFill(af) => loops::lower_array_fill(cg, af),
        HirStmtKind::ArrayCopy(ac) => loops::lower_array_copy(cg, ac),
        HirStmtKind::ArrayMove(am) => loops::lower_array_move(cg, am),
        HirStmtKind::NestedItem(item) => match item {
            // Nested functions are lifted to `HirProgram.functions` and emitted by
            // the top-level walk; the nest-point marker emits nothing.
            NestedItemRef::Function(_) => Ok(()),
            // Sema rejects with E0705.
            NestedItemRef::Type(_) => Err(internal_err(msg::NESTED_TYPE_LEAKED_PAST_SEMA)),
        },
        HirStmtKind::Error => Err(internal_err(msg::HIR_STMT_ERROR_REACHED_CODEGEN)),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
