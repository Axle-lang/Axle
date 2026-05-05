//! HIR statement lowering.
//!
//! C.HIR.1 scope: `Return(None|Some)` + `Expression(...)` +
//! `VariableDecl`. Bigger control-flow shapes land in later
//! commits.

use super::dispatch_expr as expr;
use super::exit::ExitReason;
use super::ops::srem_abs_peephole;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirStmt, HirStmtKind};

pub(super) fn lower_block<'ctx, 'hir>(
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

pub(super) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    stmt: &HirStmt,
) -> Result<(), CodegenError> {
    match &stmt.kind {
        HirStmtKind::Return(opt) => lower_return(cg, opt.as_ref()),
        HirStmtKind::Expression(e) => {
            expr::lower(cg, e)?;
            Ok(())
        }
        HirStmtKind::VariableDecl(v) => {
            lower_variable_decl(cg, v.local.0, &v.name, &v.ty, v.init.as_ref())
        }

        HirStmtKind::If(i) => lower_if(
            cg,
            &i.condition,
            &i.then_block,
            i.else_block.as_ref(),
            i.else_if.as_deref(),
        ),

        HirStmtKind::While(w) => super::loops::while_stmt(cg, w),
        HirStmtKind::DoWhile(dw) => super::loops::do_while(cg, dw),

        HirStmtKind::Break => lower_break(cg),
        HirStmtKind::Continue => lower_continue(cg),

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
        }) => lower_switch(cg, value, cases, default.as_ref()),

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
        HirStmtKind::SuperCall(axle_hir::HirSuperCall { args }) => {
            super::super_call::super_call(cg, args)
        }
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

fn lower_switch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &axle_hir::HirExpr,
    cases: &[axle_hir::HirSwitchCase],
    default: Option<&HirBlock>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let v = expr::lower(cg, value)?.into_int_value();

    let exit_bb = cg
        .context
        .append_basic_block(function, labels::LL_SWITCH_EXIT);
    let default_bb = cg
        .context
        .append_basic_block(function, labels::LL_SWITCH_DEFAULT);

    let mut case_blocks = Vec::with_capacity(cases.len());
    let mut case_values = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let bb = cg
            .context
            .append_basic_block(function, &labels::ll_switch_case(i));
        case_blocks.push(bb);
        for cv in &c.values {
            let lowered = expr::lower(cg, cv)?.into_int_value();
            case_values.push((lowered, bb));
        }
    }

    cg.mcg.builder.build_switch(v, default_bb, &case_values)?;

    for (bb, c) in case_blocks.iter().zip(cases.iter()) {
        cg.mcg.builder.position_at_end(*bb);
        lower_block(cg, &c.body)?;
        if !cg.current_block_is_terminated() {
            cg.mcg.builder.build_unconditional_branch(exit_bb)?;
        }
    }

    cg.mcg.builder.position_at_end(default_bb);
    if let Some(d) = default {
        lower_block(cg, d)?;
    }
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(exit_bb)?;
    }

    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_return<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Evaluate the return value (if any) BEFORE the canonical exit
    // chain runs so any locals it reads are still live when defers
    // execute.
    let return_value = match value {
        Some(e) => Some(expr::lower(cg, e)?),
        None => None,
    };
    cg.emit_function_exit(ExitReason::Return {
        value: return_value,
    })
}

fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local_id: u32,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Sema's `slot_class::run` downgrades locals that are never
    // mutated and never address-taken to `SlotClass::Direct`. With
    // no `Assign(Local(_), _)` and no `&local` anywhere in the
    // body, the init's SSA value IS the value at every read site,
    // regardless of intervening control flow — sema scoping
    // rejects use-before-decl outside the introducing scope, so
    // the decl's def site dominates every later read. Skip the
    // alloca + store + load chain that mem2reg would have folded
    // at -O1+; bind the SSA value directly via `LocalSlot::Direct`.
    let slot_class = cg
        .state
        .local_slot_classes
        .get(&local_id)
        .copied()
        .unwrap_or(axle_hir::SlotClass::Alloca);
    if matches!(slot_class, axle_hir::SlotClass::Direct) {
        let init_expr = init.ok_or_else(|| internal_err(msg::direct_local_no_initialiser(name)))?;
        let v = expr::lower(cg, init_expr)?;
        let v = super::numeric::coerce_numeric(cg, v, ty)?;
        cg.state
            .locals
            .insert(local_id, super::slot::LocalSlot::Direct(v));
        return Ok(());
    }
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, name)?;
    if let Some(init_expr) = init {
        let v = expr::lower(cg, init_expr)?;
        // Coerce the initialiser to the slot width — `let n : i64 = i32_expr`
        // is accepted by sema (assignability widens), but LLVM `store` needs
        // an exact-width match.
        let v = super::numeric::coerce_numeric(cg, v, ty)?;
        cg.mcg.builder.build_store(alloca, v)?;
        // Heap-typed locals (`HeapOwned<T>`, `HeapShared<T>`,
        // `Borrow<T>`, `ArenaRef<T>`) cache the SSA pointer here so
        // the first `arr[i]` access doesn't have to re-emit the
        // `load ptr, ptr %arr` to recover the buffer. When the var
        // decl is in the function entry block (the typical case for
        // top-level `let`s), `record_heap_ptr` promotes the entry
        // into the function-scoped cache so every subsequent
        // access — across loop iterations and dominator-disjoint
        // BBs — hits without reloading. The cache is dropped on
        // re-assignment to the same local
        // (`invalidate_heap_ptr`) and on alias-leaking calls
        // (`clear_local_load_cache`).
        if ty.is_pointer_like() {
            if let inkwell::values::BasicValueEnum::PointerValue(p) = v {
                // Decl dominates every later use (sema scoping); use
                // the dominator-stable variant so the entry lands in
                // the function-scoped cache and survives across BBs.
                cg.record_heap_ptr_dominator_stable(super::ctx::HeapPtrSlot::Local(local_id), p);
            }
        }
        // Prime the per-block load cache with the init value. The
        // store we just emitted writes `v` into the alloca; a
        // subsequent `load_local` in the same block would otherwise
        // re-emit `load i32, ptr %x` even though `v` is in hand. The
        // assignment path (`assign` / `compound`) already calls
        // `record_local_load` after its store via
        // `refresh_local_cache_after_store`; the variable-decl path
        // had the same store but missed the cache prime, so the
        // common idiom `let x = expr; if (x < 0) { … }` paid a
        // redundant reload at -O0. Fix is symmetric with the
        // assign-side cache prime — same ownership rules apply
        // (cleared on block change by `rotate_caches_for_current_block`,
        // on alias-leaking calls, on `&local`).
        cg.record_local_load(local_id, v);
    }
    cg.state
        .locals
        .insert(local_id, super::slot::LocalSlot::Alloca(alloca));
    Ok(())
}

fn lower_if<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    condition: &HirExpr,
    then_block: &HirBlock,
    else_block: Option<&HirBlock>,
    else_if: Option<&HirStmt>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let cond = expr::lower(cg, condition)?.into_int_value();

    // If the source has no `else` and no `else if` arm, the cond's
    // false-edge can branch directly to the merge BB — there's no
    // body to lower. Skip emitting an empty `if.else` BB whose only
    // instruction would be an unconditional branch to merge. Saves
    // ~3 lines of IR per such site (one per BB header + branch + at
    // -O0 LLVM doesn't drop them).
    let has_else_arm = else_block.is_some() || else_if.is_some();
    let then_bb = cg.context.append_basic_block(function, labels::LL_IF_THEN);
    let else_bb = if has_else_arm {
        Some(cg.context.append_basic_block(function, labels::LL_IF_ELSE))
    } else {
        None
    };
    // `merge_bb` is freshly allocated and never shared with a sibling
    // `if` site — every call to `lower_if` appends a new block. The
    // `unreachable` insertion at the bottom of this function relies on
    // that ownership: a shared merge_bb would let one `if`'s
    // termination decision invalidate a sibling's branch target. If a
    // future refactor wants merge_bb sharing for IR-size reasons, the
    // unreachable insert needs a `is_owned_merge_bb` flag.
    let merge_bb = cg.context.append_basic_block(function, labels::LL_IF_MERGE);

    cg.mcg
        .builder
        .build_conditional_branch(cond, then_bb, else_bb.unwrap_or(merge_bb))?;

    // then
    cg.mcg.builder.position_at_end(then_bb);
    lower_block(cg, then_block)?;
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(merge_bb)?;
    }

    // else / else-if (only when the source has one)
    if let Some(else_bb) = else_bb {
        cg.mcg.builder.position_at_end(else_bb);
        if let Some(eb) = else_block {
            lower_block(cg, eb)?;
        } else if let Some(ei) = else_if {
            lower(cg, ei)?;
        }
        if !cg.current_block_is_terminated() {
            cg.mcg.builder.build_unconditional_branch(merge_bb)?;
        }
    }

    // merge — leave the builder positioned at it even if both
    // branches returned; a later stmt will put instructions in
    // the merge, and if it stays empty LLVM verify will catch an
    // unterminated block. We insert an unreachable if needed.
    cg.mcg.builder.position_at_end(merge_bb);
    // Query the block directly: if `merge_bb` has no incoming uses
    // after the two branches were lowered, nothing jumps to it, so
    // terminate it with `unreachable` to keep verify happy.
    if merge_bb.get_first_use().is_none() {
        cg.mcg.builder.build_unreachable()?;
    }
    Ok(())
}

fn lower_break(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let target = cg
        .state
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err(msg::BREAK_OUTSIDE_LOOP))?;
    // Emit any cleanup pushed inside the loop body (e.g. a
    // `synchronized` mutex unlock) before the unconditional branch.
    // Without this, `synchronized { ... break; ... }` would leak the
    // mutex on the break path.
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    cg.mcg
        .builder
        .build_unconditional_branch(target.break_block)?;
    Ok(())
}

fn lower_continue<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> Result<(), CodegenError> {
    let target = cg
        .state
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err(msg::CONTINUE_OUTSIDE_LOOP))?;
    cg.emit_cleanups_above_depth(target.cleanup_depth)?;
    cg.mcg
        .builder
        .build_unconditional_branch(target.continue_block)?;
    Ok(())
}

#[cfg(test)]
#[path = "stmt_tests.rs"]
mod tests;
