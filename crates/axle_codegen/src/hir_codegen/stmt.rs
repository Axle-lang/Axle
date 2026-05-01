//! HIR statement lowering.
//!
//! C.HIR.1 scope: `Return(None|Some)` + `Expression(...)` +
//! `VariableDecl`. Bigger control-flow shapes land in later
//! commits.

use super::expr;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirStmt, HirStmtKind};

pub(super) fn lower_block<'ctx, 'hir>(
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
        }) => {
            // `for x of (lo..hi)` is the only currently-lowered shape.
            // Anything else fails loudly: the previous fallback
            // silently ran the body **exactly once** with zero-
            // initialised bindings (audit P-CG bind_for_pattern stub),
            // producing binaries that "compiled" but didn't honour
            // the source semantics. Iterator-protocol lowering is
            // tracked as Wave 5 of the audit.
            match &iterable.ty {
                axle_hir::HirType::Range(elem_ty) => {
                    super::loops::for_of_range(cg, pattern, iterable, elem_ty, body)
                }
                _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
            }
        }
        HirStmtKind::ForIn(axle_hir::HirForInStmt {
            pattern,
            iterable,
            body,
        }) => match &iterable.ty {
            axle_hir::HirType::Range(elem_ty) => {
                super::loops::for_of_range(cg, pattern, iterable, elem_ty, body)
            }
            _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
        },

        HirStmtKind::Switch(axle_hir::HirSwitchStmt {
            value,
            cases,
            default,
        }) => lower_switch(cg, value, cases, default.as_ref()),

        HirStmtKind::Throw(e) => super::exceptions::throw_stmt(cg, e),
        HirStmtKind::Free(e) => super::misc::free_stmt(cg, e),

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
            super::misc::super_call(cg, args)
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
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Evaluate the return value (if any) BEFORE flushing defers so
    // any locals referenced by the expression are still live. Defers
    // then run in LIFO, after which the terminator closes the block.
    let return_value = match value {
        Some(e) => Some(expr::lower(cg, e)?),
        None => None,
    };
    cg.flush_pending_defers()?;
    cg.emit_pending_cleanups()?;
    super::functions::emit_arena_reset_if_used(cg)?;
    match return_value {
        Some(v) => cg.builder.build_return(Some(&v))?,
        None => cg.builder.build_return(None)?,
    };
    Ok(())
}

fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local_id: u32,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.type_mapper.map(ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, name)?;
    if let Some(init_expr) = init {
        let v = expr::lower(cg, init_expr)?;
        // Coerce the initialiser to the slot width — `let n : i64 = i32_expr`
        // is accepted by sema (assignability widens), but LLVM `store` needs
        // an exact-width match.
        let v = super::numeric::coerce_numeric(cg, v, ty)?;
        cg.builder.build_store(alloca, v)?;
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

    let then_bb = cg.context.append_basic_block(function, labels::LL_IF_THEN);
    let else_bb = cg.context.append_basic_block(function, labels::LL_IF_ELSE);
    let merge_bb = cg.context.append_basic_block(function, labels::LL_IF_MERGE);

    cg.builder
        .build_conditional_branch(cond, then_bb, else_bb)?;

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
    // Query the block directly: if `merge_bb` has no incoming uses
    // after the two branches were lowered, nothing jumps to it, so
    // terminate it with `unreachable` to keep verify happy.
    if merge_bb.get_first_use().is_none() {
        cg.builder.build_unreachable()?;
    }
    Ok(())
}

fn lower_break(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let target = cg
        .state
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err("break outside loop"))?;
    cg.builder.build_unconditional_branch(target.break_block)?;
    Ok(())
}

fn lower_continue<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> Result<(), CodegenError> {
    let target = cg
        .state
        .loop_stack
        .last()
        .copied()
        .ok_or_else(|| internal_err("continue outside loop"))?;
    cg.builder
        .build_unconditional_branch(target.continue_block)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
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
            kind: axle_hir::HirFunctionKind::Free,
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

    /// Audit Wave 1.1: `for-of` over a non-Range iterable used to
    /// silently lower as a single-pass body with zero-initialised
    /// bindings (`bind_for_pattern` + `lower_degenerate_loop`). The
    /// fix rejects it with `CodegenError::Unsupported`. Iterator
    /// protocol lowering is Wave 5.
    #[test]
    fn for_of_non_range_is_rejected_with_unsupported() {
        use crate::error::CodegenError;
        use axle_hir::{HirForOfStmt, HirForPattern, LocalId};

        let iterable = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            // Anything that is NOT `HirType::Range(_)` triggers the
            // rejection path. An I32 expression stands in for any
            // user-supplied non-range value.
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable,
                body: HirBlock::new(vec![], Span::dummy()),
            }),
            Span::dummy(),
        )];
        let f = mk("f", HirType::Unit, stmts);

        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let errs =
            compile_hir_to_module(&hir, &ctx, "t").expect_err("non-range for-of must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Unsupported { .. })),
            "expected at least one CodegenError::Unsupported, got {:?}",
            errs
        );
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
