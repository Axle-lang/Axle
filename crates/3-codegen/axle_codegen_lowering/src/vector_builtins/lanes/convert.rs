//! Lane conversions: `Convert { to }`, `Saturate { to }`, `Reinterpret { to }`.
//!
//! `shape` is the operand's; the destination rides on the op, so nothing here
//! reads an argument's type.
//!
//! `convert` is the scalar `as` lane by lane: one instruction (or one
//! saturating intrinsic) chosen by the two lane kinds, their widths and the
//! signedness the scalar cast reads. `saturate` clamps in the source width
//! before truncating, the shape x86 selects as a saturating pack (`vpmovsdw`,
//! `vpackuswb`); `reinterpret` is a `bitcast`.

use std::cmp::Ordering;

use axle_hir_core::vector::{VectorElem, VectorShape};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Value, Vector};
use axle_codegen_llvm_kernel::types::VectorRepr;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::vector_builtins::arithmetic::lanewise::call_lane_intrinsic;
use crate::vector_builtins::{call_intrinsic, vec_llvm_ty, ProgramCodegen};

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

/// `to.convert(v)`: the scalar `as`, lane by lane.
///
/// | From → to | Lowering |
/// |---|---|
/// | integer → integer | extend by the source's signedness, truncate, or the same bits |
/// | integer → float | `sitofp` / `uitofp`, rounded to nearest |
/// | float → float | `fpext` / `fptrunc` |
/// | float → integer | `llvm.fptosi.sat` / `fptoui.sat` by the target's signedness: toward zero, clamped, `NaN` to `0` |
pub(in crate::vector_builtins) fn lower_convert<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    to: VectorElem,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let v = operand(cg, args)?;
    let target = vec_llvm_ty(cg, VectorShape::new(to, shape.lanes))?;
    let out = match (shape.elem.is_float(), to.is_float()) {
        (false, false) => resize_integer_lanes(cg, v, shape, to, target)?,
        (false, true) => {
            let of = Signedness::from_signed(shape.elem.is_signed());
            cg.ir()
                .lanes_int_to_float(v, target, of, labels::LL_VEC_CONVERT)?
        }
        (true, true) => cg
            .ir()
            .lanes_float_resize(v, target, labels::LL_VEC_CONVERT)?,
        (true, false) => float_lanes_to_integers(cg, v, shape, to, target)?,
    };

    Ok(out.into())
}

/// Float lanes to integer lanes by the saturating intrinsic the scalar `as`
/// uses, named by the *target's* signedness: `fptoui.sat` clamps a negative
/// lane to `0`, where `fptosi.sat` would hand an unsigned lane its largest
/// value.
fn float_lanes_to_integers<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    v: Vector<'ctx>,
    shape: VectorShape,
    to: VectorElem,
    target: VectorRepr<'ctx>,
) -> Result<Vector<'ctx>, CodegenError> {
    let (lanes, int_bits, float_bits) = (shape.lanes, to.bits(), shape.elem.bits());
    let name = match to.is_signed() {
        true => labels::ll_vector_fptosi_sat_intrinsic(lanes, int_bits, float_bits),
        false => labels::ll_vector_fptoui_sat_intrinsic(lanes, int_bits, float_bits),
    };

    let call = CallArgs::new().and(v);
    let site = call_intrinsic(cg, &name, &call, target.into(), labels::LL_VEC_CONVERT)?;
    let value = cg.call_basic_value(site, msg::VECTOR_BUILTIN_NO_BASIC_VALUE)?;
    Ok(downcast::expect_vector(
        value,
        msg::CONVERTED_OPERAND_IS_A_VECTOR,
    )?)
}

/// Integer lanes at another integer width: extended by the source's
/// signedness, truncated, or — at an equal width — the same bits under the
/// other lane type.
fn resize_integer_lanes<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    v: Vector<'ctx>,
    shape: VectorShape,
    to: VectorElem,
    target: VectorRepr<'ctx>,
) -> Result<Vector<'ctx>, CodegenError> {
    let (from_bits, to_bits) = (shape.elem.bits(), to.bits());
    let out = match to_bits.cmp(&from_bits) {
        Ordering::Greater if shape.elem.is_signed() => {
            cg.ir().int_s_extend(v, target, labels::LL_VEC_CONVERT)?
        }
        Ordering::Greater => cg.ir().int_z_extend(v, target, labels::LL_VEC_CONVERT)?,
        Ordering::Less => cg.ir().int_truncate(v, target, labels::LL_VEC_CONVERT)?,
        Ordering::Equal => v,
    };

    Ok(out)
}

/// `to.saturate(v)`: each lane clamped to `to`'s range in the source width,
/// then truncated. A signed source is clamped on both sides; an unsigned one
/// only from above, its floor being `0` already.
pub(in crate::vector_builtins) fn lower_saturate<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    to: VectorElem,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let v = operand(cg, args)?;
    let (low, high) = to
        .int_range()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    let clamped = match shape.elem.is_signed() {
        true => {
            let floored = bound_lanes(cg, shape, v, labels::LL_INTR_SMAX, low)?;
            bound_lanes(cg, shape, floored, labels::LL_INTR_SMIN, high)?
        }
        false => bound_lanes(cg, shape, v, labels::LL_INTR_UMIN, high)?,
    };

    let target = vec_llvm_ty(cg, VectorShape::new(to, shape.lanes))?;
    let narrowed = cg
        .ir()
        .int_truncate(clamped, target, labels::LL_VEC_SATURATE)?;
    Ok(narrowed.into())
}

/// Each lane of `v` against `bound` through the lane minimum or maximum
/// `intrinsic` names: a maximum holds the lane at or above the bound, a minimum
/// at or below it.
fn bound_lanes<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    shape: VectorShape,
    v: Vector<'ctx>,
    intrinsic: &str,
    bound: i128,
) -> Result<Vector<'ctx>, CodegenError> {
    let bound_lanes = splat_in(cg, shape, bound)?;
    let args = CallArgs::new().and(v).and(bound_lanes);
    call_lane_intrinsic(cg, intrinsic, shape, args, labels::LL_VEC_SATURATE)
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
pub(in crate::vector_builtins) fn lower_reinterpret<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    to: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let v = operand(cg, args)?;
    let target = vec_llvm_ty(cg, to)?;
    let cast: Vector<'ctx> = cg.ir().bit_cast(v, target, labels::LL_VEC_REINTERPRET)?;
    Ok(cast.into())
}
