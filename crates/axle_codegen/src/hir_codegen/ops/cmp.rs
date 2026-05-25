//! Comparison op lowering: numeric `cmp` + dedicated pointer-pair
//! `cmp_pointers` path.

use super::super::numeric::{coerce_numeric, is_float, promote_pair};
use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{CmpOp, HirExpr};
use inkwell::values::BasicValueEnum;
use inkwell::{FloatPredicate, IntPredicate};

/// Lower a comparison. Always yields an `i1` (bool).
///
/// Both operands are promoted to a common numeric type through
/// `numeric::coerce_numeric` before dispatch, mirroring `arith` —
/// mixed pairs like `x == 1.5` (where `x: i32`) would otherwise
/// feed mismatched value kinds to inkwell.
pub(in crate::hir_codegen) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l_raw = cg.lower_expr(lhs)?;
    let r_raw = cg.lower_expr(rhs)?;
    // Pointer↔pointer / pointer↔null comparison: skip the numeric
    // coercion path entirely (it assumes both operands are int /
    // float) and emit `icmp eq/ne` directly on the pointer pair via
    // `ptrtoint`. Triggered by `q == null` and `q1 == q2` once the
    // strict null discipline let the comparison through sema.
    if matches!(l_raw, BasicValueEnum::PointerValue(_))
        || matches!(r_raw, BasicValueEnum::PointerValue(_))
    {
        return cmp_pointers(cg, op, l_raw, r_raw);
    }
    let common_ty = promote_pair(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
    let l = coerce_numeric(cg, l_raw, &common_ty)?;
    let r = coerce_numeric(cg, r_raw, &common_ty)?;
    if is_float(&common_ty) {
        let pred = match op {
            CmpOp::Eq => FloatPredicate::OEQ,
            CmpOp::NotEq => FloatPredicate::ONE,
            CmpOp::Less => FloatPredicate::OLT,
            CmpOp::LessEq => FloatPredicate::OLE,
            CmpOp::Greater => FloatPredicate::OGT,
            CmpOp::GreaterEq => FloatPredicate::OGE,
        };
        let cmp_result = cg.mcg.builder.build_float_compare(
            pred,
            l.into_float_value(),
            r.into_float_value(),
            labels::LL_FCMP,
        )?;
        // Float compares accept fast-math flags too; stamp via the
        // underlying instruction.
        if let Some(inst) = cmp_result.as_instruction() {
            super::super::optimization::fast_math::apply_to_instruction(
                inst,
                cg.state.bindings.current_fp_mode,
            );
        }
        Ok(cmp_result.into())
    } else {
        let pred = match op {
            CmpOp::Eq => IntPredicate::EQ,
            CmpOp::NotEq => IntPredicate::NE,
            CmpOp::Less => IntPredicate::SLT,
            CmpOp::LessEq => IntPredicate::SLE,
            CmpOp::Greater => IntPredicate::SGT,
            CmpOp::GreaterEq => IntPredicate::SGE,
        };
        Ok(cg
            .mcg
            .builder
            .build_int_compare(
                pred,
                l.into_int_value(),
                r.into_int_value(),
                labels::LL_ICMP,
            )?
            .into())
    }
}

/// Pointer comparison helper. `q == null`, `null != q`, and
/// `ptr_a == ptr_b` all route through here. We `ptrtoint i64` both
/// sides (well-defined under LLVM's pointer↔int rules for opaque
/// pointers) and emit a regular `icmp eq/ne`. Ordering ops are
/// rejected upstream — sema's `is_ordered` only accepts numeric /
/// char / unit, so a `<` between pointers can't reach this site.
fn cmp_pointers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let pred = match op {
        CmpOp::Eq => IntPredicate::EQ,
        CmpOp::NotEq => IntPredicate::NE,
        // Ordering on pointers is rejected by sema (`is_ordered`
        // only accepts numeric / char / unit). Reaching this arm
        // therefore signals a sema/codegen drift, and we fail loud
        // with `Internal` rather than silently coerce to `EQ` —
        // coercing would mask the upstream bug as a
        // wrong-but-not-crashing comparison.
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            return Err(internal_err(msg::CMP_POINTERS_ORDERED_UNSUPPORTED));
        }
    };
    let b = &cg.mcg.builder;
    // Fast path: when both operands are pointers, LLVM accepts `icmp eq ptr`
    // directly — no need to detour through ptrtoint + int icmp. Saves two
    // instructions per pointer comparison.
    if let (BasicValueEnum::PointerValue(lp), BasicValueEnum::PointerValue(rp)) = (l_raw, r_raw) {
        return Ok(b.build_int_compare(pred, lp, rp, labels::LL_ICMP)?.into());
    }
    let i64_ty = cg.context.i64_type();
    let li = match l_raw {
        BasicValueEnum::PointerValue(p) => b.build_ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => other.into_int_value(),
    };
    let ri = match r_raw {
        BasicValueEnum::PointerValue(p) => b.build_ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => other.into_int_value(),
    };
    Ok(b.build_int_compare(pred, li, ri, labels::LL_ICMP)?.into())
}
