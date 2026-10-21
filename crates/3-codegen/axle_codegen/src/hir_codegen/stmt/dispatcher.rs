//! HIR statement dispatcher — routes each `HirStmtKind` to its
//! shape-specific lowerer in a sibling module.
//!
//! `lower_block` walks `block.stmts` in source order and dispatches
//! each statement through `lower`. Multi-statement peepholes
//! (e.g. `srem` → `abs`) live in
//! `axle_sema::hir_passes::abs_idiom`: they emit a
//! single `Call(Builtin(abs), …)` HIR that codegen lowers via the
//! standard builtin path, so this dispatcher stays a strict
//! one-statement-in / one-shape-out transcriber.

use axle_hir::{HirBlock, HirStmt, HirStmtKind, NestedItemRef};

use super::if_stmt::{self, IfHints};
use super::{
    break_continue, cleanup, dispatch_expr as expr, drop_enum, exceptions, free_stmt, loops,
    return_stmt, super_call, synchronized, var_decl, ProgramCodegen,
};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::array_free;
use crate::hir_codegen::mem::reclaim_slot;
use crate::hir_codegen::{closures, read};

pub(in crate::hir_codegen) fn lower_block<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
) -> Result<(), CodegenError> {
    for stmt in &block.stmts {
        lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // Further statements are dead code — the HIR may still
            // carry them, but LLVM requires a fresh block before
            // more instructions can be emitted.
            return Ok(());
        }
    }
    // Trailing expression (invariant I11): in statement context it is evaluated
    // for its side effects only and its value dropped. The value-producing
    // `HirExprKind::Block` arm is lowered by `control::block_expr`.
    if let Some(result) = &block.result {
        expr::lower(cg, result)?;
    }
    Ok(())
}

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    stmt: &HirStmt,
) -> Result<(), CodegenError> {
    match &stmt.kind {
        HirStmtKind::Return(opt) => return_stmt::lower_return(cg, opt.as_ref()),
        HirStmtKind::Expression(e) => {
            expr::lower(cg, e)?;
            Ok(())
        }
        HirStmtKind::VariableDecl(v) => {
            var_decl::lower_variable_decl(cg, v.local, &v.name, &v.ty, v.init.as_ref())
        }

        HirStmtKind::If(i) => {
            // Both hints are stamped by sema, keyed by the condition node: the
            // cold arm by `hir_analyses::cold_fn`, the predictability by
            // `hir_analyses::loops::unpredictable_branch`. An absent key is the
            // neutral value of each.
            let hints = IfHints {
                cold_arm: read::program::cold_if_arm(cg, i.condition.id),
                predictability: read::program::branch_predictability(cg, i.condition.id),
            };
            if_stmt::lower_if(cg, &i.condition, &i.then_block, i.else_branch(), hints)
        }

        HirStmtKind::While(w) => loops::lower_while(cg, w),
        HirStmtKind::DoWhile(dw) => loops::lower_do_while(cg, dw),

        HirStmtKind::Break => break_continue::lower_break(cg),
        HirStmtKind::Continue => break_continue::lower_continue(cg),

        HirStmtKind::Block(b) => lower_block(cg, b),

        HirStmtKind::ForLoop(fl) => loops::lower_for_loop(cg, fl),

        // `for x of <iterable>`. The iterable-type dispatch (only
        // `Range` is lowered today) lives in `loops::lower_for_of`,
        // which matches `HirType` exhaustively so a future iterable
        // variant breaks the build rather than being silently rejected.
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
        } => free_stmt::lower_drop_owned_object(cg, *class_id, ptr, *nullable),
        HirStmtKind::DropArray {
            ptr,
            has_header,
            free_size,
        } => free_stmt::lower_drop_array(cg, ptr, *has_header, *free_size),
        HirStmtKind::DropEnumPayload { local, enum_ty } => {
            drop_enum::lower_drop_enum_payload(cg, *local, *enum_ty)
        }
        HirStmtKind::DropClosureEnv {
            env_local,
            tier,
            field_tys,
            owned_fields,
        } => closures::lower_drop_closure_env(cg, *env_local, *tier, field_tys, owned_fields),

        HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt {
            try_block,
            catches,
            finally_block,
            rethrow,
        }) => exceptions::lower_try_catch(cg, try_block, catches, finally_block.as_ref(), *rethrow),
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt {
            lock,
            body,
            exclusion,
        }) => synchronized::lower_synchronized(cg, lock, body, *exclusion),
        // `hir_passes::drop_insertion` takes the deferred body over and emits it
        // at every exit of its frame, interleaved LIFO with that frame's releases
        // — the interleaving is why the schedule cannot live here. That pass is
        // `PassTier::Lower`, so a surviving `Defer` is a pass that did not run.
        HirStmtKind::Defer(_) => Err(internal_err(msg::DEFER_LEAKED_PAST_SEMA)),
        HirStmtKind::SuperCall(sc) => super_call::lower_super_call(cg, sc),
        // Memset / memcpy / memmove idioms recognised by sema's
        // `transforms::array_idioms`.
        HirStmtKind::ArrayFill(af) => loops::lower_array_fill(cg, af),
        HirStmtKind::ArrayCopy(ac) => loops::lower_array_copy(cg, ac),
        HirStmtKind::ArrayMove(am) => loops::lower_array_move(cg, am),
        HirStmtKind::NestedItem(item) => match item {
            // Nested functions are lifted to the top of `HirProgram.functions`
            // during HIR construction — the body is emitted by the normal
            // top-level walk, so the nest-point marker is a no-op here.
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
