//! HIR statement dispatcher — routes each `HirStmtKind` to its
//! shape-specific lowerer in a sibling module.
//!
//! `lower_block` walks `block.stmts` in source order and dispatches
//! each statement through `lower`. Multi-statement peepholes
//! (e.g. `srem` → `abs`) live in
//! `axle_sema::hir_builder::transforms::abs_idiom`: they emit a
//! single `Call(Builtin(abs), …)` HIR that codegen lowers via the
//! standard builtin path, so this dispatcher stays a strict
//! one-statement-in / one-shape-out transcriber.

use super::dispatch_expr as expr;
use super::ProgramCodegen;
use super::{
    break_continue, cleanup, drop_enum, exceptions, free_stmt, if_stmt, loops, return_stmt,
    super_call, synchronized, var_decl,
};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::array_free;
use crate::hir_codegen::mem::reclaim_slot;
use axle_hir::{HirBlock, HirStmt, HirStmtKind};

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
    // Trailing expression (invariant I11). In statement context the
    // terminal expression is evaluated for its side effects only; its
    // value is deliberately dropped (`lower_block` returns `()`). The
    // value-producing block-expression is lowered separately by
    // `control::block_expr` (the `HirExprKind::Block` arm), which owns
    // the result and threads it to the caller.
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
            // The cold-arm hint is stamped by sema (`hir_analyses::cold_fn`),
            // keyed by the condition node; an absent key is `Neither`.
            let cold_arm = cg
                .hir
                .cold_if_arms
                .get(&i.condition.id)
                .copied()
                .unwrap_or_default();
            if_stmt::lower_if(
                cg,
                &i.condition,
                &i.then_block,
                i.else_block(),
                i.else_if(),
                cold_arm,
            )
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
        } => crate::hir_codegen::closures::lower_drop_closure_env(
            cg,
            *env_local,
            *tier,
            field_tys,
            owned_fields,
        ),

        // Statements whose runtime implementation is pending fail
        // loudly with `CodegenError::Unsupported` — silently walking
        // their bodies would produce binaries that appear to
        // "compile" but don't honour the source semantics (a
        // `try { … } catch { … }` that never catches, a
        // `defer free(ptr)` that runs eagerly).
        HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt {
            try_block,
            catches,
            finally_block,
        }) => exceptions::lower_try_catch(cg, try_block, catches, finally_block.as_ref()),
        // Sema's `checks::unsupported_features` rejects with E0703
        // before codegen runs; reaching this arm means the check was
        // skipped.
        HirStmtKind::TryResources(_) => Err(internal_err(msg::TRY_RESOURCES_LEAKED_PAST_SEMA)),
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt { lock, body }) => {
            synchronized::lower_synchronized(cg, lock.as_ref(), body)
        }
        HirStmtKind::Defer(inner) => {
            // Push onto the current function's defer frame. Flushed
            // in LIFO order by `lower_return` / `emit_body` fallback.
            // `emit_body` pushes exactly one frame per function body before
            // lowering, so a missing frame means the push/pop discipline
            // broke — fail loudly rather than silently dropping the deferred
            // body (a leaked resource / never-released lock).
            let Some(frame) = cg.state.scopes.defer_stack.last_mut() else {
                return Err(internal_err(msg::DEFER_WITHOUT_FRAME));
            };
            frame.push((**inner).clone());
            // Statement itself emits no IR — the body is deferred.
            Ok(())
        }
        HirStmtKind::SuperCall(sc) => super_call::lower_super_call(cg, sc),
        // Memset / memcpy / memmove idioms recognised by sema's
        // `transforms::array_idioms`.
        HirStmtKind::ArrayFill(af) => loops::lower_array_fill(cg, af),
        HirStmtKind::ArrayCopy(ac) => loops::lower_array_copy(cg, ac),
        HirStmtKind::ArrayMove(am) => loops::lower_array_move(cg, am),
        HirStmtKind::NestedItem(item) => match item {
            // Nested functions are lifted to the top of
            // `HirProgram.functions` during HIR construction — the
            // body is emitted independently by the normal top-level
            // function walk, so the nest-point marker is a no-op
            // for codegen purposes.
            axle_hir::NestedItemRef::Function(_) => Ok(()),
            // Sema rejects with E0705.
            axle_hir::NestedItemRef::Type(_) => {
                Err(internal_err(msg::NESTED_TYPE_LEAKED_PAST_SEMA))
            }
        },
        HirStmtKind::Error => Err(internal_err(msg::HIR_STMT_ERROR_REACHED_CODEGEN)),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
