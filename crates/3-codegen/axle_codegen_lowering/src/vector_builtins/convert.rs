//! Lane conversions: `Convert { to }`, `Saturate { to }`, `Reinterpret { to }`.
//!
//! `shape` is the operand's; the destination rides on the op, so nothing here
//! reads an argument's type. `convert` is one instruction chosen by the two
//! widths and the source's signedness. `saturate` clamps in the source width
//! before truncating, which is the shape x86 selects as a saturating pack
//! (`vpmovsdw`, `vpackuswb`); `reinterpret` is a `bitcast`.

use std::cmp::Ordering;

use axle_hir_core::vector::{VectorElem, VectorShape};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Value, Vector};

use super::lanewise::call_lane_intrinsic;
use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

fn operand<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
) -> Result<Vector<'ctx>, CodegenError> {
    let [arg] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };
    let v = cg.lower_expr(arg)?;
    Ok(downcast::expect_vector(
        v,
        msg::CONVERTED_OPERAND_IS_A_VECTOR,
    )?)
}

/// `to.convert(v)`: extend by the source's signedness, truncate, or — at an
/// equal width — hand the same bits back under the other lane type.
pub(super) fn lower_convert<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    to: VectorElem,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let v = operand(cg, args)?;
    let target = vec_llvm_ty(cg, VectorShape::new(to, shape.lanes))?;
    let (from_bits, to_bits) = (shape.elem.bits(), to.bits());
    let out = match to_bits.cmp(&from_bits) {
        Ordering::Greater if shape.elem.is_signed() => {
            cg.ir().int_s_extend(v, target, labels::LL_VEC_CONVERT)?
        }
        Ordering::Greater => cg.ir().int_z_extend(v, target, labels::LL_VEC_CONVERT)?,
        Ordering::Less => cg.ir().int_truncate(v, target, labels::LL_VEC_CONVERT)?,
        Ordering::Equal => v,
    };
    Ok(out.into())
}

/// `to.saturate(v)`: each lane clamped to `to`'s range in the source width,
/// then truncated. A signed source is clamped on both sides; an unsigned one
/// only from above, its floor being `0` already.
pub(super) fn lower_saturate<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    to: VectorElem,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let v = operand(cg, args)?;
    let (low, high) = to
        .int_range()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    let high_lanes = splat_in(cg, shape, high)?;
    let clamped = if shape.elem.is_signed() {
        let low_lanes = splat_in(cg, shape, low)?;
        let floored_args = CallArgs::new().and(v).and(low_lanes);
        let floored = call_lane_intrinsic(
            cg,
            labels::LL_INTR_SMAX,
            shape,
            floored_args,
            labels::LL_VEC_SATURATE,
        )?;
        let clamped_args = CallArgs::new().and(floored).and(high_lanes);
        call_lane_intrinsic(
            cg,
            labels::LL_INTR_SMIN,
            shape,
            clamped_args,
            labels::LL_VEC_SATURATE,
        )?
    } else {
        let clamped_args = CallArgs::new().and(v).and(high_lanes);
        call_lane_intrinsic(
            cg,
            labels::LL_INTR_UMIN,
            shape,
            clamped_args,
            labels::LL_VEC_SATURATE,
        )?
    };
    let target = vec_llvm_ty(cg, VectorShape::new(to, shape.lanes))?;
    Ok(cg
        .ir()
        .int_truncate(clamped, target, labels::LL_VEC_SATURATE)?
        .into())
}

/// Every lane of `shape` holding `value`, which fits the lane by sema's
/// narrowing rule: a narrower lane's bounds always fit a wider one.
fn splat_in<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    shape: VectorShape,
    value: i128,
) -> Result<Vector<'ctx>, CodegenError> {
    let ty = vec_llvm_ty(cg, shape)?;
    let lane = cg
        .types()
        .int_of_width(shape.elem.bits())
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    Ok(ty.try_splat(cg.ir().const_exact(lane, value)?)?)
}

/// `to.reinterpret(v)`: the same bits, typed as `to`.
pub(super) fn lower_reinterpret<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    to: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let v = operand(cg, args)?;
    let target = vec_llvm_ty(cg, to)?;
    let cast: Vector<'ctx> = cg.ir().bit_cast(v, target, labels::LL_VEC_REINTERPRET)?;
    Ok(cast.into())
}
