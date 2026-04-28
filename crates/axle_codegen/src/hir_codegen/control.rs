//! Control flow in expression position: `Ternary`, `If`, `Block`.
//!
//! All three produce a value and are lowered as basic-block
//! diamonds with a phi at the merge.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirType};
use inkwell::values::{BasicValue, BasicValueEnum};

pub(super) fn ternary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    diamond(cg, cond, then_expr, else_expr, result_ty)
}

pub(super) fn if_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    diamond(cg, cond, then_expr, else_expr, result_ty)
}

fn diamond<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: &HirExpr,
    then_expr: &HirExpr,
    else_expr: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let function = cg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let c = cg.lower_expr(cond)?.into_int_value();
    let then_bb = cg.context.append_basic_block(function, labels::LL_IFX_THEN);
    let else_bb = cg.context.append_basic_block(function, labels::LL_IFX_ELSE);
    let merge_bb = cg
        .context
        .append_basic_block(function, labels::LL_IFX_MERGE);

    cg.builder.build_conditional_branch(c, then_bb, else_bb)?;

    // Guard the fall-through branch into merge against a body that
    // already terminated (inner `return`, `throw`, `break`). LLVM
    // rejects a second terminator on the same block.
    let (t_val, t_exit) = lower_branch(cg, then_bb, then_expr, merge_bb)?;
    let (e_val, e_exit) = lower_branch(cg, else_bb, else_expr, merge_bb)?;

    cg.builder.position_at_end(merge_bb);
    let ty = cg.type_mapper.map(result_ty)?;

    // Both arms must produce the same LLVM type or the phi is
    // malformed. A sema bug upstream (permissive assignability)
    // would otherwise crash LLVM verify far from the real source.
    match (t_val, e_val) {
        (Some(tv), Some(ev)) => {
            if tv.get_type() != ev.get_type() {
                return Err(internal_err(msg::diamond_type_mismatch(
                    tv.get_type(),
                    ev.get_type(),
                )));
            }
            // Invariant: a branch that returned `Some(value)` must have
            // a live exit block to wire the phi against. Vague 5 (F-29)
            // turned the former `expect()` panics into typed Internal
            // errors so a sema bug surfaces as a Diagnostic instead of
            // crashing the compiler.
            let t_exit = t_exit.ok_or_else(|| {
                internal_err("if-expression then-branch produced a value but no exit block")
            })?;
            let e_exit = e_exit.ok_or_else(|| {
                internal_err("if-expression else-branch produced a value but no exit block")
            })?;
            let phi = cg.builder.build_phi(ty, labels::LL_IFX_PHI)?;
            phi.add_incoming(&[
                (&tv as &dyn BasicValue<'ctx>, t_exit),
                (&ev as &dyn BasicValue<'ctx>, e_exit),
            ]);
            Ok(phi.as_basic_value())
        }
        // One branch terminated early — phi has a single incoming
        // and the merge value mirrors the live branch.
        (Some(v), None) => {
            let t_exit = t_exit.ok_or_else(|| {
                internal_err("if-expression then-branch produced a value but no exit block")
            })?;
            let phi = cg.builder.build_phi(ty, labels::LL_IFX_PHI)?;
            phi.add_incoming(&[(&v as &dyn BasicValue<'ctx>, t_exit)]);
            Ok(phi.as_basic_value())
        }
        (None, Some(v)) => {
            let e_exit = e_exit.ok_or_else(|| {
                internal_err("if-expression else-branch produced a value but no exit block")
            })?;
            let phi = cg.builder.build_phi(ty, labels::LL_IFX_PHI)?;
            phi.add_incoming(&[(&v as &dyn BasicValue<'ctx>, e_exit)]);
            Ok(phi.as_basic_value())
        }
        // Both branches terminated early (e.g. both `return`). The
        // merge is dead; cap it with `unreachable` and hand back a
        // zero of `ty` so callers don't trip on a None.
        (None, None) => {
            cg.builder.build_unreachable()?;
            Ok(cg.zero_of(ty))
        }
    }
}

/// Position at `entry_bb`, lower the branch expression, and bridge
/// the exit block to `merge_bb` unless the branch already terminated
/// (inner `return` / `throw` / `break`). Returns `(value, exit_bb)`
/// pairs where both fields are `None` for a branch that terminated
/// before producing a value.
fn lower_branch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    entry_bb: inkwell::basic_block::BasicBlock<'ctx>,
    expr: &HirExpr,
    merge_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<
    (
        Option<BasicValueEnum<'ctx>>,
        Option<inkwell::basic_block::BasicBlock<'ctx>>,
    ),
    CodegenError,
> {
    cg.builder.position_at_end(entry_bb);
    let val = cg.lower_expr(expr)?;
    if cg.current_block_is_terminated() {
        return Ok((None, None));
    }
    let exit = cg.builder.get_insert_block();
    cg.builder.build_unconditional_branch(merge_bb)?;
    Ok((Some(val), exit))
}

/// `Block(HirBlock)` as an expression — walks the stmts and returns
/// the trailing `result` value. A block without a trailing expression
/// evaluates to `Unit` (`i8 0`).
///
/// Important: `super::stmt::lower_block` already evaluates `block.result`
/// for its side effects on the statement path (function bodies, if-stmt
/// branches, loop bodies) where the value is discarded. In expression
/// position we own the result, so we lower the stmts on our own and
/// evaluate `result` once.
pub(super) fn block_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    block: &HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    for stmt in &block.stmts {
        super::stmt::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            // Early terminator (inner `return` / `throw` / `break`).
            // Merge value is unreachable; hand back a zero of Unit so
            // callers in a phi slot still have something to store.
            return Ok(cg.unit_placeholder());
        }
    }
    match &block.result {
        Some(r) => cg.lower_expr(r),
        None => Ok(cg.unit_placeholder()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }
    fn bool_lit(b: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    }

    fn wrap(ret_expr: HirExpr, ret: HirType) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(ret_expr)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn ternary_returns_phi() {
        let t = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Ternary(axle_hir::HirConditional {
                cond: Box::new(bool_lit(true)),
                then_expr: Box::new(int(1)),
                else_expr: Box::new(int(2)),
            }),
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(t, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn if_as_expression_returns_phi() {
        let i = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::If(axle_hir::HirConditional {
                cond: Box::new(bool_lit(false)),
                then_expr: Box::new(int(10)),
                else_expr: Box::new(int(20)),
            }),
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(i, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn block_expression_with_tail() {
        let b = HirBlock::with_result(vec![], int(7), Span::dummy());
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(b)),
        );
        let mut hir = HirProgram::new();
        hir.push_function(wrap(e, HirType::I32));
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }
}
