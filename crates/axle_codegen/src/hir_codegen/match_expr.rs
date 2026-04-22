//! `match value { arm... }` chained-compare lowering. Audit §5.1 +
//! C.HIR.10e. Today honours `Pattern::Literal({Int,Bool,Char})` and
//! `Pattern::Wildcard`; variant / range / or / binding patterns fall
//! through to the default until enum variant lowering lands.

use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

pub(super) fn match_expr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    scrutinee: &HirExpr,
    arms: &[axle_hir::HirMatchArm],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    use axle_ast::expression::ExpressionKind as Ast;
    use axle_ast::Pattern;

    let scrutinee_val = cg.lower_expr(scrutinee)?;
    let llvm_result_ty = cg.type_mapper.map(result_ty)?;

    let current_fn = cg.current_function()?;

    let merge_bb = cg.context.append_basic_block(current_fn, labels::LL_MATCH_MERGE);
    let merge_alloca = cg
        .builder
        .build_alloca(llvm_result_ty, labels::LL_MATCH_SLOT)?;
    cg.builder
        .build_store(merge_alloca, cg.zero_of(llvm_result_ty))?;

    for (i, arm) in arms.iter().enumerate() {
        let arm_body_bb = cg
            .context
            .append_basic_block(current_fn, &labels::ll_match_arm(i));
        let next_bb = cg
            .context
            .append_basic_block(current_fn, &labels::ll_match_next(i));

        let matches: inkwell::values::IntValue<'ctx> = match &arm.pattern {
            Pattern::Wildcard | Pattern::Binding(_) => cg.context.bool_type().const_int(1, false),
            Pattern::Literal(expr) => match &expr.kind {
                Ast::IntLiteral(n) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*n as u64, true);
                    cg.builder.build_int_compare(
                        inkwell::IntPredicate::EQ,
                        sv,
                        lit,
                        labels::LL_MATCH_EQ,
                    )?
                }
                Ast::BoolLiteral(b) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*b as u64, false);
                    cg.builder.build_int_compare(
                        inkwell::IntPredicate::EQ,
                        sv,
                        lit,
                        labels::LL_MATCH_EQ,
                    )?
                }
                Ast::CharLiteral(c) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*c as u64, false);
                    cg.builder.build_int_compare(
                        inkwell::IntPredicate::EQ,
                        sv,
                        lit,
                        labels::LL_MATCH_EQ,
                    )?
                }
                _ => cg.context.bool_type().const_int(0, false),
            },
            _ => cg.context.bool_type().const_int(0, false),
        };

        cg.builder
            .build_conditional_branch(matches, arm_body_bb, next_bb)?;

        cg.builder.position_at_end(arm_body_bb);
        let body_val = cg.lower_expr(&arm.body)?;
        cg.builder.build_store(merge_alloca, body_val)?;
        cg.builder.build_unconditional_branch(merge_bb)?;

        cg.builder.position_at_end(next_bb);
    }

    cg.builder.build_unconditional_branch(merge_bb)?;

    cg.builder.position_at_end(merge_bb);
    cg.builder
        .build_load(llvm_result_ty, merge_alloca, labels::LL_MATCH_VAL)
        .map_err(Into::into)
}
