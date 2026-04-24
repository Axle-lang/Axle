//! `match value { arm... }` chained-compare lowering. Audit §5.1 +
//! C.HIR.10e. Honours `HirPattern::{Wildcard, Binding, IntLiteral,
//! BoolLiteral, CharLiteral}`; `HirPattern::Unsupported` fails loudly
//! via `CodegenError::Unsupported` (audit C4 / BUG-CG-19) rather than
//! the previous silent `const_int(0, false)` fallback that made every
//! variant / range / or pattern "never match".

use super::HirCodegen;
use crate::error::{unsupported, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirPattern, HirType};
use inkwell::values::{BasicValueEnum, IntValue};

pub(super) fn match_expr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    scrutinee: &HirExpr,
    arms: &[axle_hir::HirMatchArm],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let scrutinee_val = cg.lower_expr(scrutinee)?;
    let scrutinee_ll_ty = cg.type_mapper.map(&scrutinee.ty)?;
    let llvm_result_ty = cg.type_mapper.map(result_ty)?;

    let current_fn = cg.current_function()?;

    let merge_bb = cg.context.append_basic_block(current_fn, labels::LL_MATCH_MERGE);
    let merge_alloca = cg.build_entry_alloca(llvm_result_ty, labels::LL_MATCH_SLOT)?;
    cg.builder
        .build_store(merge_alloca, cg.zero_of(llvm_result_ty))?;

    for (i, arm) in arms.iter().enumerate() {
        let arm_body_bb = cg
            .context
            .append_basic_block(current_fn, &labels::ll_match_arm(i));
        let next_bb = cg
            .context
            .append_basic_block(current_fn, &labels::ll_match_next(i));

        let matches = pattern_matches(cg, &arm.pattern, scrutinee_val)?;

        cg.builder
            .build_conditional_branch(matches, arm_body_bb, next_bb)?;

        cg.builder.position_at_end(arm_body_bb);
        // BUG-CG-27: a `Binding(local_id)` pattern must materialise
        // the scrutinee in that local's slot before the arm body
        // runs, or `y => y * 2` reads from an unbound id.
        if let HirPattern::Binding(local_id) = &arm.pattern {
            let slot = cg.build_entry_alloca(scrutinee_ll_ty, labels::LL_MATCH_BIND)?;
            cg.builder.build_store(slot, scrutinee_val)?;
            cg.locals.insert(local_id.0, slot);
        }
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

/// Lower a `HirPattern` into the `i1` comparison value that drives
/// `build_conditional_branch`. `HirPattern::Unsupported` escalates to
/// `CodegenError::Unsupported` so the match never silently treats an
/// uncovered pattern as "always false" (BUG-CG-19).
fn pattern_matches<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    pat: &HirPattern,
    scrutinee: BasicValueEnum<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let true_v = cg.const_bool(true);
    match pat {
        HirPattern::Wildcard | HirPattern::Binding(_) => Ok(true_v),
        HirPattern::IntLiteral(n) => {
            let sv = scrutinee.into_int_value();
            let lit = sv.get_type().const_int(*n as u64, true);
            cg.builder
                .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                .map_err(Into::into)
        }
        HirPattern::BoolLiteral(b) => {
            let sv = scrutinee.into_int_value();
            let lit = sv.get_type().const_int(*b as u64, false);
            cg.builder
                .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                .map_err(Into::into)
        }
        HirPattern::CharLiteral(c) => {
            let sv = scrutinee.into_int_value();
            let lit = sv.get_type().const_int(*c as u64, false);
            cg.builder
                .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                .map_err(Into::into)
        }
        HirPattern::Unsupported(what) => {
            Err(unsupported(format!("match arm pattern — {}", what)))
        }
    }
}
