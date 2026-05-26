//! Lane-wise comparison lowerings — currently `Eq`.
//!
//! `a.eq(b)` emits an LLVM vector compare followed by a sign-extension
//! to the operand's lane width so the result vector carries `-1`
//! (all-bits-set) in matching lanes and `0` in non-matching lanes.
//! That shape is what [`super::mask::lower_movemask`] consumes via the
//! MSB-pack reduction; keeping the two lane widths identical means no
//! bitcast lives between the comparison and the mask step.
//!
//! Integer lanes use `icmp eq`; float lanes use `fcmp oeq` (ordered:
//! both operands non-NaN). Either is followed by `sext <Nxi1>` to the
//! lane integer width — for float lanes that's the bit-equivalent
//! integer shape (`f32xN` → `i32xN`).

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, VectorShape};
use inkwell::values::BasicValueEnum;
use inkwell::{FloatPredicate, IntPredicate};

/// `a.eq(b)` — `<lanes x elem>` × `<lanes x elem>` → `<lanes x elem>`
/// (-1 in matching lanes, 0 elsewhere). Float lanes return the
/// bit-equivalent integer shape so callers can immediately bitcast
/// to the value-vector if needed; here we keep `Vec<elem, lanes>` by
/// sign-extending into the same elem width.
pub(super) fn lower_eq<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let a = cg.lower_expr(&args[0])?.into_vector_value();
    let b = cg.lower_expr(&args[1])?.into_vector_value();
    let result_ty = vec_llvm_ty(cg, shape)?;
    let cmp = if shape.elem.is_float() {
        cg.mcg
            .builder
            .build_float_compare(FloatPredicate::OEQ, a, b, labels::LL_VEC_EQ)?
    } else {
        cg.mcg
            .builder
            .build_int_compare(IntPredicate::EQ, a, b, labels::LL_VEC_EQ)?
    };
    let widened = cg
        .mcg
        .builder
        .build_int_s_extend(cmp, result_ty, labels::LL_VEC_EQ)?;
    Ok(widened.into())
}
