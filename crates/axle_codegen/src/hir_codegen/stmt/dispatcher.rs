//! HIR statement dispatcher — routes each `HirStmtKind` to its
//! shape-specific lowerer in a sibling module.
//!
//! `lower_block` runs the multi-statement peephole pass first
//! (`srem_abs_peephole`, …), then dispatches each remaining
//! statement through `lower`. Both entry points sit here because
//! the per-shape lowerings (`if_stmt`, `switch_stmt`, …) recurse
//! back into `lower_block` to walk their bodies.

use super::dispatch_expr as expr;
use super::ops::srem_abs_peephole;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use axle_hir::{HirBlock, HirStmt, HirStmtKind};
use inkwell::values::BasicValueEnum;

/// Re-export of `expr::lower` so sibling shape files use a stable
/// name (`dispatcher::lower_expr`) without importing the legacy
/// `dispatch_expr` alias themselves.
pub(in crate::hir_codegen) fn lower_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    e: &axle_hir::HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    expr::lower(cg, e)
}

pub(in crate::hir_codegen) fn lower_block<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
) -> Result<(), CodegenError> {
    let mut i = 0;
    while i < block.stmts.len() {
        // Multi-statement peepholes run before the regular per-stmt
        // lowering. Each peephole inspects `block.stmts[i..]` and
        // returns the number of statements it consumed (0 for a
        // miss). Currently registered:
        //   * srem-then-abs (`let v = e % c; if (v < 0) v = -v;`)
        //     → single `@llvm.abs.iN(%srem)` call.
        let consumed = srem_abs_peephole::try_lower_pair(cg, &block.stmts[i..])?;
        if consumed > 0 {
            i += consumed;
            if cg.current_block_is_terminated() {
                return Ok(());
            }
            continue;
        }
        lower(cg, &block.stmts[i])?;
        if cg.current_block_is_terminated() {
            // Further statements are dead code — the HIR may still
            // carry them, but LLVM requires a fresh block before
            // more instructions can be emitted.
            return Ok(());
        }
        i += 1;
    }
    // Trailing expression (invariant I11). We evaluate it for its
    // side effects and leave its value on the stack for the caller
    // to consume. Caller (function emit) decides whether to return
    // it.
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
        HirStmtKind::Return(opt) => super::return_stmt::lower_return(cg, opt.as_ref()),
        HirStmtKind::Expression(e) => {
            expr::lower(cg, e)?;
            Ok(())
        }
        HirStmtKind::VariableDecl(v) => {
            super::var_decl::lower_variable_decl(cg, v.local.0, &v.name, &v.ty, v.init.as_ref())
        }

        HirStmtKind::If(i) => super::if_stmt::lower_if(
            cg,
            &i.condition,
            &i.then_block,
            i.else_block.as_ref(),
            i.else_if.as_deref(),
        ),

        HirStmtKind::While(w) => super::loops::while_stmt(cg, w),
        HirStmtKind::DoWhile(dw) => super::loops::do_while(cg, dw),

        HirStmtKind::Break => super::break_continue::lower_break(cg),
        HirStmtKind::Continue => super::break_continue::lower_continue(cg),

        HirStmtKind::Block(b) => lower_block(cg, b),

        HirStmtKind::ForLoop(fl) => super::loops::for_loop(cg, fl),

        HirStmtKind::ForOf(axle_hir::HirForOfStmt {
            pattern,
            iterable,
            body,
            vectorize_hint,
        }) => {
            // `for x of (lo..hi)` is the only currently-lowered shape.
            // Anything else fails loudly. Iterator-protocol lowering
            // is pending.
            match &iterable.ty {
                axle_hir::HirType::Range(elem_ty) => super::loops::for_of_range(
                    cg,
                    pattern,
                    iterable,
                    elem_ty,
                    body,
                    *vectorize_hint,
                ),
                _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
            }
        }
        HirStmtKind::ForIn(axle_hir::HirForInStmt {
            pattern,
            iterable,
            body,
            vectorize_hint,
        }) => match &iterable.ty {
            axle_hir::HirType::Range(elem_ty) => {
                super::loops::for_of_range(cg, pattern, iterable, elem_ty, body, *vectorize_hint)
            }
            _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
        },

        HirStmtKind::Switch(axle_hir::HirSwitchStmt {
            value,
            cases,
            default,
        }) => super::switch_stmt::lower_switch(cg, value, cases, default.as_ref()),

        HirStmtKind::Throw(e) => super::exceptions::throw_stmt(cg, e),
        HirStmtKind::Free(e) => super::free_stmt::free_stmt(cg, e),

        // Statements whose runtime implementation is pending fail
        // loudly with `CodegenError::Unsupported` — silently walking
        // their bodies would produce binaries that appear to
        // "compile" but don't honour the source semantics (a
        // `try { … } catch { … }` that never catches, a
        // `defer free(ptr)` that runs eagerly).
        HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt { try_block, catches }) => {
            super::exceptions::try_catch_stmt(cg, try_block, catches)
        }
        HirStmtKind::TryResources(_) => Err(unsupported(msg::UNSUPPORTED_TRY_RESOURCES)),
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt { lock, body }) => {
            super::synchronized::synchronized_stmt(cg, lock.as_ref(), body)
        }
        HirStmtKind::Defer(inner) => {
            // Push onto the current function's defer frame. Flushed
            // in LIFO order by `lower_return` / `emit_body` fallback.
            if let Some(frame) = cg.state.defer_stack.last_mut() {
                frame.push((**inner).clone());
            }
            // Statement itself emits no IR — the body is deferred.
            Ok(())
        }
        HirStmtKind::SuperCall(sc) => super::super_call::super_call(cg, sc),
        HirStmtKind::Unset(_) => Err(unsupported(msg::UNSUPPORTED_UNSET)),
        HirStmtKind::NestedItem(item) => match item {
            // Nested functions are lifted to the top of
            // `HirProgram.functions` during HIR construction — the
            // body is emitted independently by the normal top-level
            // function walk, so the nest-point marker is a no-op
            // for codegen purposes.
            axle_hir::NestedItemRef::Function(_) => Ok(()),
            axle_hir::NestedItemRef::Type(_) => Err(unsupported(msg::UNSUPPORTED_NESTED_TYPE)),
        },
        HirStmtKind::Error => Err(internal_err(msg::HIR_STMT_ERROR_REACHED_CODEGEN)),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
