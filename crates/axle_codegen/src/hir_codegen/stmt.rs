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

pub(super) fn lower_block<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    block: &HirBlock,
) -> Result<(), CodegenError> {
    for stmt in &block.stmts {
        lower(cg, stmt)?;
        if current_block_is_terminated(cg) {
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

pub(super) fn lower<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    stmt: &HirStmt,
) -> Result<(), CodegenError> {
    match &stmt.kind {
        HirStmtKind::Return(opt) => lower_return(cg, opt.as_ref()),
        HirStmtKind::Expression(e) => {
            expr::lower(cg, e)?;
            Ok(())
        }
        HirStmtKind::VariableDecl {
            local,
            name,
            ty,
            init,
            ..
        } => lower_variable_decl(cg, local.0, name, ty, init.as_ref()),

        HirStmtKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => lower_if(
            cg,
            condition,
            then_block,
            else_block.as_ref(),
            else_if.as_deref(),
        ),

        HirStmtKind::While { condition, body } => lower_while(cg, condition, body),
        HirStmtKind::DoWhile { body, condition } => lower_do_while(cg, body, condition),

        HirStmtKind::Break => lower_break(cg),
        HirStmtKind::Continue => lower_continue(cg),

        HirStmtKind::Block(b) => lower_block(cg, b),

        HirStmtKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => lower_for_loop(
            cg,
            init.as_deref(),
            condition.as_ref(),
            update.as_ref(),
            body,
        ),

        HirStmtKind::ForOf { pattern, body, .. }
        | HirStmtKind::ForIn { pattern, body, .. } => {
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

        HirStmtKind::Switch { value, cases, default } => {
            lower_switch(cg, value, cases, default.as_ref())
        }

        HirStmtKind::Throw(e) => super::misc::throw_stmt(cg, e),
        HirStmtKind::Free(e) => super::misc::free_stmt(cg, e),

        // Try/resources/synchronized/defer/super/unset/nested-item
        // still need runtime support or richer state on the HirCodegen.
        // Walk their sub-blocks so any contained statements verify
        // and return `Ok(())`.
        HirStmtKind::TryCatch { try_block, catches } => {
            lower_block(cg, try_block)?;
            for c in catches {
                lower_block(cg, &c.body)?;
            }
            Ok(())
        }
        HirStmtKind::TryResources { body, .. }
        | HirStmtKind::Synchronized { body, .. } => lower_block(cg, body),
        HirStmtKind::Defer(inner) => lower(cg, inner),
        HirStmtKind::SuperCall { args } => {
            for a in args {
                let _ = expr::lower(cg, a)?;
            }
            Ok(())
        }
        HirStmtKind::Unset(_) => Ok(()),
        HirStmtKind::NestedItem(_) => Ok(()),
    }
}

fn lower_for_loop<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    init: Option<&HirStmt>,
    condition: Option<&axle_hir::HirExpr>,
    update: Option<&axle_hir::HirExpr>,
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

    cg.builder
        .build_unconditional_branch(header_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(header_bb);
    let cond = match condition {
        Some(c) => expr::lower(cg, c)?.into_int_value(),
        None => cg.context.bool_type().const_int(1, false),
    };
    cg.builder
        .build_conditional_branch(cond, body_bb, exit_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: update_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(update_bb)
            .map_err(llvm_err)?;
    }

    cg.builder.position_at_end(update_bb);
    if let Some(u) = update {
        let _ = expr::lower(cg, u)?;
    }
    cg.builder
        .build_unconditional_branch(header_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

/// Allocate a zeroed i64 slot for each binding in an
/// iteration pattern. Keeps identifier resolution happy inside
/// the degenerate-loop body; the real iteration rewrite will
/// replace this stub with the iterator protocol's
/// element-store.
fn bind_for_pattern<'ctx>(
    cg: &mut HirCodegen<'ctx>,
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
        let alloca = cg
            .builder
            .build_alloca(elem_ty, labels::LL_FOR_BIND)
            .map_err(llvm_err)?;
        cg.builder
            .build_store(alloca, elem_ty.const_zero())
            .map_err(llvm_err)?;
        cg.locals.insert(id, alloca);
    }
    Ok(())
}

fn lower_degenerate_loop<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let body_bb = cg.context.append_basic_block(function, labels::LL_LOOP_BODY);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_LOOP_EXIT);
    cg.builder
        .build_unconditional_branch(body_bb)
        .map_err(llvm_err)?;
    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: exit_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(exit_bb)
            .map_err(llvm_err)?;
    }
    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_switch<'ctx>(
    cg: &mut HirCodegen<'ctx>,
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
            .append_basic_block(function, &format!("switch.case.{}", i));
        case_blocks.push(bb);
        for cv in &c.values {
            let lowered = expr::lower(cg, cv)?.into_int_value();
            case_values.push((lowered, bb));
        }
    }

    cg.builder
        .build_switch(v, default_bb, &case_values)
        .map_err(llvm_err)?;

    for (bb, c) in case_blocks.iter().zip(cases.iter()) {
        cg.builder.position_at_end(*bb);
        lower_block(cg, &c.body)?;
        if !current_block_is_terminated(cg) {
            cg.builder
                .build_unconditional_branch(exit_bb)
                .map_err(llvm_err)?;
        }
    }

    cg.builder.position_at_end(default_bb);
    if let Some(d) = default {
        lower_block(cg, d)?;
    }
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(exit_bb)
            .map_err(llvm_err)?;
    }

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_return<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    value: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    match value {
        Some(e) => {
            let v = expr::lower(cg, e)?;
            cg.builder
                .build_return(Some(&v))
                .map_err(|e| CodegenError::LlvmError {
                    message: e.to_string(),
                })?;
        }
        None => {
            cg.builder
                .build_return(None)
                .map_err(|e| CodegenError::LlvmError {
                    message: e.to_string(),
                })?;
        }
    }
    Ok(())
}

fn lower_variable_decl<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    local_id: u32,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.type_mapper.map(ty)?;
    let alloca = cg
        .builder
        .build_alloca(llvm_ty, name)
        .map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })?;
    if let Some(init_expr) = init {
        let v = expr::lower(cg, init_expr)?;
        cg.builder
            .build_store(alloca, v)
            .map_err(|e| CodegenError::LlvmError {
                message: e.to_string(),
            })?;
    }
    cg.locals.insert(local_id, alloca);
    Ok(())
}

fn current_block_is_terminated<'ctx>(cg: &HirCodegen<'ctx>) -> bool {
    cg.builder
        .get_insert_block()
        .and_then(|b| b.get_terminator())
        .is_some()
}

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

fn current_function<'ctx>(cg: &HirCodegen<'ctx>) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
    cg.builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "no enclosing function".into(),
        })
}

fn lower_if<'ctx>(
    cg: &mut HirCodegen<'ctx>,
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

    cg.builder
        .build_conditional_branch(cond, then_bb, else_bb)
        .map_err(llvm_err)?;

    // then
    cg.builder.position_at_end(then_bb);
    lower_block(cg, then_block)?;
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(merge_bb)
            .map_err(llvm_err)?;
    }

    // else / else-if
    cg.builder.position_at_end(else_bb);
    if let Some(eb) = else_block {
        lower_block(cg, eb)?;
    } else if let Some(ei) = else_if {
        lower(cg, ei)?;
    }
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(merge_bb)
            .map_err(llvm_err)?;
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
        cg.builder
            .build_unreachable()
            .map_err(llvm_err)?;
    }
    Ok(())
}

fn then_is_dead<'ctx>(
    _cg: &HirCodegen<'ctx>,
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

fn lower_while<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    condition: &HirExpr,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let header_bb = cg.context.append_basic_block(function, labels::LL_WHILE_HEADER);
    let body_bb = cg.context.append_basic_block(function, labels::LL_WHILE_BODY);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_WHILE_EXIT);

    // Jump from the current block into the header.
    cg.builder
        .build_unconditional_branch(header_bb)
        .map_err(llvm_err)?;

    // Header: evaluate cond, branch to body or exit.
    cg.builder.position_at_end(header_bb);
    let cond = expr::lower(cg, condition)?.into_int_value();
    cg.builder
        .build_conditional_branch(cond, body_bb, exit_bb)
        .map_err(llvm_err)?;

    // Body — push loop context so break/continue resolve.
    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: header_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(header_bb)
            .map_err(llvm_err)?;
    }

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_do_while<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    body: &HirBlock,
    condition: &HirExpr,
) -> Result<(), CodegenError> {
    let function = current_function(cg)?;
    let body_bb = cg.context.append_basic_block(function, "do.body");
    let cond_bb = cg.context.append_basic_block(function, "do.cond");
    let exit_bb = cg.context.append_basic_block(function, "do.exit");

    cg.builder
        .build_unconditional_branch(body_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(body_bb);
    cg.loop_stack.push(LoopContext {
        continue_block: cond_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.loop_stack.pop();
    if !current_block_is_terminated(cg) {
        cg.builder
            .build_unconditional_branch(cond_bb)
            .map_err(llvm_err)?;
    }

    cg.builder.position_at_end(cond_bb);
    let cond = expr::lower(cg, condition)?.into_int_value();
    cg.builder
        .build_conditional_branch(cond, body_bb, exit_bb)
        .map_err(llvm_err)?;

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

fn lower_break<'ctx>(cg: &mut HirCodegen<'ctx>) -> Result<(), CodegenError> {
    let target = cg.loop_stack.last().copied().ok_or_else(|| CodegenError::Internal {
        message: "break outside loop".into(),
    })?;
    cg.builder
        .build_unconditional_branch(target.break_block)
        .map_err(llvm_err)?;
    Ok(())
}

fn lower_continue<'ctx>(cg: &mut HirCodegen<'ctx>) -> Result<(), CodegenError> {
    let target = cg.loop_stack.last().copied().ok_or_else(|| CodegenError::Internal {
        message: "continue outside loop".into(),
    })?;
    cg.builder
        .build_unconditional_branch(target.continue_block)
        .map_err(llvm_err)?;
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
            HirStmtKind::If {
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
            },
            Span::dummy(),
        )];
        run(mk("f", HirType::I32, stmts));
    }

    #[test]
    fn while_with_break_compiles() {
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::While {
                    condition: bool_lit(true),
                    body: HirBlock::new(
                        vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
                        Span::dummy(),
                    ),
                },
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
                HirStmtKind::DoWhile {
                    body: HirBlock::new(
                        vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
                        Span::dummy(),
                    ),
                    condition: bool_lit(false),
                },
                Span::dummy(),
            ),
            HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
        ];
        run(mk("f", HirType::I32, stmts));
    }
}
