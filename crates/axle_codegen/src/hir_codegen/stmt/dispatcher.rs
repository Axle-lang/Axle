//! HIR statement dispatcher — routes each `HirStmtKind` to its
//! shape-specific lowerer in a sibling module.
//!
//! `lower_block` walks `block.stmts` in source order and dispatches
//! each statement through `lower`. The multi-statement peephole that
//! used to live here (`srem_abs_peephole`) was retired in audit
//! `AXLE_HIR_AUDIT_REPORT.md` §3.4 in favour of a sema-side rewrite
//! (`axle_sema::hir_builder::transforms::abs_idiom`) that produces a
//! single `Call(Builtin(abs), [e % c])` statement codegen lowers via
//! the standard builtin path.

use super::dispatch_expr as expr;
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
    for stmt in &block.stmts {
        lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // Further statements are dead code — the HIR may still
            // carry them, but LLVM requires a fresh block before
            // more instructions can be emitted.
            return Ok(());
        }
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

        // `for x of (lo..hi)` and `for x in (lo..hi)` share the same
        // codegen — both require a `Range` iterable today. Audit §4.4
        // factored the duplicated arms to one helper.
        HirStmtKind::ForOf(axle_hir::HirForOfStmt {
            pattern,
            iterable,
            body,
            vectorize_hint,
            has_outer_continue,
        })
        | HirStmtKind::ForIn(axle_hir::HirForInStmt {
            pattern,
            iterable,
            body,
            vectorize_hint,
            has_outer_continue,
        }) => match &iterable.ty {
            axle_hir::HirType::Range(elem_ty) => {
                // Auto-attach `llvm.loop.unroll.disable` on small-trip
                // outer loops whose body holds a heavy inner loop —
                // LLVM's UnrollPass would otherwise duplicate the body
                // K times for zero perf benefit on a memory-bound
                // workload (the inner loop's DRAM traffic dominates).
                // Source-level `@vectorize` / `@unroll` always wins.
                use super::loops::auto_hint::{
                    contains_heavy_inner_loop, has_non_affine_indexed_read, small_const_zero_to_n,
                };
                // Two complementary auto-hints (mutually exclusive
                // because a small-trip outer loop with a heavy inner
                // body wouldn't itself benefit from inner-style
                // unroll). Source `@vectorize` / `@unroll` always wins.
                //
                //   1. Cap unroll on small-trip outer loops whose
                //      body holds a heavy inner loop — LLVM would
                //      otherwise duplicate the body K times for zero
                //      perf gain on a memory-bound workload.
                //   2. Bump unroll on bodies whose indexed read goes
                //      through a mutable index (random-access via
                //      `arr[v]` where `v` is written in the same
                //      body). The default 2× under-saturates the
                //      out-of-order core's load buffer; 8× lets ~8
                //      cache-miss loads stay in flight, hiding the
                //      ~150-cycle DRAM latency.
                let effective_hint = if vectorize_hint.is_some() {
                    *vectorize_hint
                } else if small_const_zero_to_n(iterable).is_some()
                    && contains_heavy_inner_loop(body)
                {
                    Some(axle_common::VectorizeHint::UnrollDisable)
                } else {
                    // Random-access lookup gate: only fires when the
                    // for-of's induction local can be identified
                    // (single-binding pattern). Destructure patterns
                    // never carry the simple-induction shape, so
                    // they fall through to no-hint.
                    let bumped = if let axle_hir::HirForPattern::Identifier(ind) = pattern {
                        has_non_affine_indexed_read(body, *ind)
                    } else {
                        false
                    };
                    if bumped {
                        Some(axle_common::VectorizeHint::Unroll(8))
                    } else {
                        None
                    }
                };
                super::loops::for_of_range(
                    cg,
                    pattern,
                    iterable,
                    elem_ty,
                    body,
                    effective_hint,
                    *has_outer_continue,
                )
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
        // Sema's `checks::unsupported_features` rejects with E0703
        // before codegen runs (audit `AXLE_HIR_AUDIT_REPORT.md`
        // §4.6); reaching this arm means the check was skipped.
        HirStmtKind::TryResources(_) => Err(internal_err(msg::TRY_RESOURCES_LEAKED_PAST_SEMA)),
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt { lock, body }) => {
            super::synchronized::synchronized_stmt(cg, lock.as_ref(), body)
        }
        HirStmtKind::Defer(inner) => {
            // Push onto the current function's defer frame. Flushed
            // in LIFO order by `lower_return` / `emit_body` fallback.
            if let Some(frame) = cg.state.scopes.defer_stack.last_mut() {
                frame.push((**inner).clone());
            }
            // Statement itself emits no IR — the body is deferred.
            Ok(())
        }
        HirStmtKind::SuperCall(sc) => super::super_call::super_call(cg, sc),
        // Memset / memcpy idioms recognised by sema's
        // `transforms::array_idioms`. Audit
        // `AXLE_HIR_AUDIT_REPORT.md` §3.5.
        HirStmtKind::ArrayFill(af) => super::loops::array_fill(cg, af),
        HirStmtKind::ArrayCopy(ac) => super::loops::array_copy(cg, ac),
        // Same rationale: rejected by sema with E0704.
        HirStmtKind::Unset(_) => Err(internal_err(msg::UNSET_LEAKED_PAST_SEMA)),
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
