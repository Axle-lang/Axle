//! HIR statement lowering.
//!
//! C.HIR.1 scope: `Return(None|Some)` + `Expression(...)` +
//! `VariableDecl`. Bigger control-flow shapes land in later
//! commits.

use super::expr;
use super::HirCodegen;
use crate::labels;
use super::LoopContext;
use crate::error::CodegenError;
use axle_hir::{HirBlock, HirExpr, HirStmt, HirStmtKind};

pub(super) fn lower_block<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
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

pub(super) fn lower<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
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

        HirStmtKind::While(w) => lower_while(cg, &w.condition, &w.body),
        HirStmtKind::DoWhile(dw) => lower_do_while(cg, &dw.body, &dw.condition),

        HirStmtKind::Break => lower_break(cg),
        HirStmtKind::Continue => lower_continue(cg),

        HirStmtKind::Block(b) => lower_block(cg, b),

        HirStmtKind::ForLoop(fl) => lower_for_loop(
            cg,
            fl.init.as_deref(),
            fl.condition.as_ref(),
            fl.update.as_ref(),
            &fl.body,
        ),

        HirStmtKind::ForOf(axle_hir::HirForOfStmt{ pattern, body, .. })
        | HirStmtKind::ForIn(axle_hir::HirForInStmt{ pattern, body, .. }) => {
            // MVP: walk the body once, binding the iteration
            // pattern(s) to zeroed allocas so any `Local(id)`
            // reference inside the body resolves. Real iteration
            // lowering (counted / iterator protocol) lands when
            // runtime iterators are wired — the test matrix that
            // exercises real iteration coverage is
            // `crates/axle_cli/tests/hir_ab.rs`.
            bind_for_pattern(cg, pattern)?;
            lower_degenerate_loop(cg, body)
        }

        HirStmtKind::Switch(axle_hir::HirSwitchStmt{ value, cases, default }) => {
            lower_switch(cg, value, cases, default.as_ref())
        }

        HirStmtKind::Throw(e) => super::misc::throw_stmt(cg, e),
        HirStmtKind::Free(e) => super::misc::free_stmt(cg, e),

        // Audit V4 §4.1 / §18 Phase H.2 — statements that have no
        // runtime implementation yet now fail loudly with
        // `CodegenError::Unsupported` instead of silently walking
        // their bodies and returning Ok. A `try { … } catch { … }`
        // used to "compile" and produce a binary that never caught
        // anything; a `defer free(ptr)` ran eagerly instead of at
        // scope exit. Both classes of bug are now surface-level
        // diagnostics at codegen time.
        //
        // TryResources keeps the walk-body fallback because
        // `tests/samples/compile_pass/control_flow/try_resources.axle`
        // still relies on it; moving that sample is a separate commit.
        HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt{ .. }) => Err(CodegenError::Unsupported {
            feature: "try/catch (LLVM landing pads — audit V4 §18 Phase H.6)".into(),
        }),
        HirStmtKind::TryResources(axle_hir::HirTryResourcesStmt{ body, .. }) => lower_block(cg, body),
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt { lock, body }) => {
            super::misc::synchronized_stmt(cg, lock.as_ref(), body)
        }
        HirStmtKind::Defer(inner) => {
            // Push onto the current function's defer frame. Flushed
            // in LIFO order by `lower_return` / `emit_body` fallback
            // (audit V4 §18 Phase H.1).
            if let Some(frame) = cg.defer_stack.last_mut() {
                frame.push((**inner).clone());
            }
            // Statement itself emits no IR — the body is deferred.
            Ok(())
        }
        HirStmtKind::SuperCall(axle_hir::HirSuperCall { args }) => {
            super::misc::super_call(cg, args)
        }
        HirStmtKind::Unset(_) => Err(CodegenError::Unsupported {
            feature: "unset statement (no defined runtime semantics)".into(),
        }),
        HirStmtKind::NestedItem(_) => Err(CodegenError::Unsupported {
            feature: "nested declarations (fn-in-fn / class-in-fn)".into(),
        }),
        HirStmtKind::Error => Err(CodegenError::Internal {
            message: "HirStmtKind::Error reached codegen — sema should have stopped compilation"
                .into(),
        }),
    }
}

fn lower_for_loop<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    init: Option<&HirStmt>,
    condition: Option<&HirExpr>,
    update: Option<&HirExpr>,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    if let Some(i) = init {
        lower(cg, i)?;
    }
    let function = current_function(cg)?;
    let header_bb = cg.context.append_basic_block(function, labels::LL_FOR_HEADER);
    let body_bb = cg.context.append_basic_block(function, labels::LL_FOR_BODY);
    let update_bb = cg.context.append_basic_block(function, labels::LL_FOR_UPDATE);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_FOR_EXIT);

    cg.builder.build_unconditional_branch(header_bb)?;

    cg.builder.position_at_end(header_bb);
    let cond = match condition {
        Some(c) => expr::lower(cg, c)?.into_int_value(),
        None => cg.context.bool_type().const_int(1, false),
    };
    cg.builder.build_conditional_branch(cond, body_bb, exit_bb)?;

    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: update_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(update_bb)?;
    }

    cg.builder.position_at_end(update_bb);
    if let Some(u) = update {
        let _ = expr::lower(cg, u)?;
    }
    cg.builder.build_unconditional_branch(header_bb)?;
    cg.builder.position_at_end(exit_bb);
    Ok(())
}

/// Allocate a zeroed i64 slot for each binding in an
/// iteration pattern. Keeps identifier resolution happy inside
/// the degenerate-loop body; the real iteration rewrite will
/// replace this stub with the iterator protocol's
/// element-store.
fn bind_for_pattern<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    pattern: &axle_hir::HirForPattern,
) -> Result<(), CodegenError> {
    use axle_hir::HirForPattern;
    let ids: Vec<u32> = match pattern {
        HirForPattern::Identifier(id) => vec![id.0],
        HirForPattern::Destructure(ids) => ids.iter().map(|l| l.0).collect(),
    };
    let elem_ty = cg.context.i64_type();
    for id in ids {
        if cg.locals.contains_key(&id) {
            continue;
        }
        let alloca = cg.builder.build_alloca(elem_ty, labels::LL_FOR_BIND)?;
        cg.builder.build_store(alloca, elem_ty.const_zero())?;
        cg.locals.insert(id, alloca);
    }
    Ok(())
}

fn lower_degenerate_loop<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let body_bb = cg.context.append_basic_block(function, labels::LL_LOOP_BODY);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_LOOP_EXIT);
    cg.builder.build_unconditional_branch(body_bb)?;
    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: exit_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(exit_bb)?;
    }
    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_switch<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    value: &axle_hir::HirExpr,
    cases: &[axle_hir::HirSwitchCase],
    default: Option<&HirBlock>,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let v = expr::lower(cg, value)?.into_int_value();

    let exit_bb = cg.context.append_basic_block(function, labels::LL_SWITCH_EXIT);
    let default_bb = cg.context.append_basic_block(function, labels::LL_SWITCH_DEFAULT);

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

    cg.builder.build_switch(v, default_bb, &case_values)?;

    for (bb, c) in case_blocks.iter().zip(cases.iter()) {
        cg.builder.position_at_end(*bb);
        lower_block(cg, &c.body)?;
        if !cg.current_block_is_terminated() {
            cg.builder.build_unconditional_branch(exit_bb)?;
        }
    }

    cg.builder.position_at_end(default_bb);
    if let Some(d) = default {
        lower_block(cg, d)?;
    }
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(exit_bb)?;
    }

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_return<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    value: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Evaluate the return value (if any) BEFORE flushing defers so
    // any locals referenced by the expression are still live. Defers
    // then run in LIFO, after which the terminator closes the block
    // (audit V4 §18 Phase H.1).
    let return_value = match value {
        Some(e) => Some(expr::lower(cg, e)?),
        None => None,
    };
    cg.flush_pending_defers()?;
    match return_value {
        Some(v) => cg.builder.build_return(Some(&v))?,
        None => cg.builder.build_return(None)?,
    };
    Ok(())
}

fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    local_id: u32,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.type_mapper.map(ty)?;
    let alloca = cg.builder.build_alloca(llvm_ty, name)?;
    if let Some(init_expr) = init {
        let v = expr::lower(cg, init_expr)?;
        cg.builder.build_store(alloca, v)?;
    }
    cg.locals.insert(local_id, alloca);
    Ok(())
}

fn current_function<'ctx, 'hir>(cg: &HirCodegen<'ctx, 'hir>) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
    cg.builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "no enclosing function".into(),
        })
}

fn lower_if<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    condition: &HirExpr,
    then_block: &HirBlock,
    else_block: Option<&HirBlock>,
    else_if: Option<&HirStmt>,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let cond = expr::lower(cg, condition)?.into_int_value();

    let then_bb = cg.context.append_basic_block(function, labels::LL_IF_THEN);
    let else_bb = cg.context.append_basic_block(function, labels::LL_IF_ELSE);
    let merge_bb = cg.context.append_basic_block(function, labels::LL_IF_MERGE);

    cg.builder.build_conditional_branch(cond, then_bb, else_bb)?;

    // then
    cg.builder.position_at_end(then_bb);
    lower_block(cg, then_block)?;
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(merge_bb)?;
    }

    // else / else-if
    cg.builder.position_at_end(else_bb);
    if let Some(eb) = else_block {
        lower_block(cg, eb)?;
    } else if let Some(ei) = else_if {
        lower(cg, ei)?;
    }
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(merge_bb)?;
    }

    // merge — leave the builder positioned at it even if both
    // branches returned; a later stmt will put instructions in
    // the merge, and if it stays empty LLVM verify will catch an
    // unterminated block. We insert an unreachable if needed.
    cg.builder.position_at_end(merge_bb);
    // If both branches terminated, merge is unreachable — drop it.
    if then_is_dead(cg, then_bb, else_bb, merge_bb) {
        // Both predecessors terminated with return/branch elsewhere;
        // we still need merge terminated so the function verifies.
        cg.builder.build_unreachable()?;
    }
    Ok(())
}

fn then_is_dead<'ctx, 'hir>(
    _cg: &HirCodegen<'ctx, 'hir>,
    then_bb: inkwell::basic_block::BasicBlock<'ctx>,
    else_bb: inkwell::basic_block::BasicBlock<'ctx>,
    merge_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> bool {
    // If the merge block has no predecessors, nothing branches to
    // it — it will never execute. Conservative check: was neither
    // `then_bb` nor `else_bb` branched to `merge_bb` (i.e. both
    // terminated with something else — a return, break, continue)?
    let then_term = then_bb.get_terminator();
    let else_term = else_bb.get_terminator();
    // `merge_bb` is unreachable when both predecessors terminated
    // without an unconditional branch INTO merge.
    let branches_to_merge = |t: Option<inkwell::values::InstructionValue<'ctx>>| {
        t.map(|ti| {
            for i in 0..ti.get_num_operands() {
                if let Some(op) = ti.get_operand(i) {
                    if let Some(bb) = op.right() {
                        if bb == merge_bb {
                            return true;
                        }
                    }
                }
            }
            false
        })
        .unwrap_or(false)
    };
    !(branches_to_merge(then_term) || branches_to_merge(else_term))
}

fn lower_while<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    condition: &HirExpr,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let header_bb = cg.context.append_basic_block(function, labels::LL_WHILE_HEADER);
    let body_bb = cg.context.append_basic_block(function, labels::LL_WHILE_BODY);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_WHILE_EXIT);

    // Jump from the current block into the header.
    cg.builder.build_unconditional_branch(header_bb)?;

    // Header: evaluate cond, branch to body or exit.
    cg.builder.position_at_end(header_bb);
    let cond = expr::lower(cg, condition)?.into_int_value();
    cg.builder.build_conditional_branch(cond, body_bb, exit_bb)?;

    // Body — push loop context so break/continue resolve.
    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: header_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(header_bb)?;
    }

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_do_while<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    body: &HirBlock,
    condition: &HirExpr,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let body_bb = cg.context.append_basic_block(function, labels::LL_DO_BODY);
    let cond_bb = cg.context.append_basic_block(function, labels::LL_DO_COND);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_DO_EXIT);

    cg.builder.build_unconditional_branch(body_bb)?;

    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: cond_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(cond_bb)?;
    }

    cg.builder.position_at_end(cond_bb);
    let cond = expr::lower(cg, condition)?.into_int_value();
    cg.builder.build_conditional_branch(cond, body_bb, exit_bb)?;

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_break(cg: &mut HirCodegen) -> Result<(), CodegenError> {
    let target = cg.loop_stack.last().copied().ok_or_else(|| CodegenError::Internal {
        message: "break outside loop".into(),
    })?;
    cg.builder.build_unconditional_branch(target.break_block)?;
    Ok(())
}

fn lower_continue<'ctx, 'hir>(cg: &mut HirCodegen<'ctx, 'hir>) -> Result<(), CodegenError> {
    let target = cg.loop_stack.last().copied().ok_or_else(|| CodegenError::Internal {
        message: "continue outside loop".into(),
    })?;
    cg.builder.build_unconditional_branch(target.continue_block)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn bool_lit(b: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    }
    fn int_lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn run(f: HirFunction) {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
    }

    fn mk(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn if_then_else_returns_each_branch() {
        // fn f() : i32 { if true { return 1; } else { return 2; } }
        let stmts = vec![HirStmt::new(
            HirStmtKind::If(axle_hir::HirIfStmt {
                condition: bool_lit(true),
                then_block: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Return(Some(int_lit(1))),
                        Span::dummy(),
                    )],
                    Span::dummy(),
                ),
                else_block: Some(HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Return(Some(int_lit(2))),
                        Span::dummy(),
                    )],
                    Span::dummy(),
                )),
                else_if: None,
            }),
            Span::dummy(),
        )];
        run(mk("f", HirType::I32, stmts));
    }

    #[test]
    fn while_with_break_compiles() {
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::While(axle_hir::HirWhileStmt {
                    condition: bool_lit(true),
                    body: HirBlock::new(
                        vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
                        Span::dummy(),
                    ),
                }),
                Span::dummy(),
            ),
            HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
        ];
        run(mk("f", HirType::I32, stmts));
    }

    #[test]
    fn do_while_with_continue_compiles() {
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::DoWhile(axle_hir::HirDoWhileStmt {
                    body: HirBlock::new(
                        vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
                        Span::dummy(),
                    ),
                    condition: bool_lit(false),
                }),
                Span::dummy(),
            ),
            HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
        ];
        run(mk("f", HirType::I32, stmts));
    }
}
