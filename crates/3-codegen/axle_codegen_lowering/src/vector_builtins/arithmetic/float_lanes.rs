//! Lane-by-lane float ops: `laneMin` / `laneMax` by the scalar `min` / `max`
//! rule, and `abs` / `sqrt` / `floor` / `ceil` / `trunc` / `round` through
//! LLVM's lane-generic float intrinsics.
//!
//! Each one answers, lane by lane, what the scalar method of the same name
//! answers, so a vector and a loop over its lanes agree on every bit:
//!
//! | Op | Lowering | Agrees with |
//! |---|---|---|
//! | `laneMin` | `a < b ? a : b` (the kernel's `combine_lanes`) | `f64.min`, `b` on a NaN |
//! | `laneMax` | `a > b ? a : b` | `f64.max` |
//! | `abs` | `llvm.fabs` | `f64.abs`, `-0.0` → `+0.0` |
//! | `sqrt` | `llvm.sqrt` | `f64.sqrt`, correctly rounded |
//! | `floor` / `ceil` / `trunc` | `llvm.floor` / `ceil` / `trunc` | the scalar rounders |
//! | `round` | `llvm.round`, half away from zero | `f64.round` before its `as i64` |
//!
//! `minps` / `maxps` answer exactly the compare-and-select pair, and SSE4.1's
//! `roundps` covers the three directed rounders, so every row is one or two
//! instructions on the build's baseline.

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Value, Vector};

use super::lanewise::{call_lane_intrinsic, lower_vector, two_operands};
use super::reduce::Extremum;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::fast_math;
use crate::ProgramCodegen;

/// A float lane op that is one lane-generic LLVM intrinsic.
#[derive(Debug, Clone, Copy)]
pub(in crate::vector_builtins) enum FloatLane {
    Abs,
    Sqrt,
    Floor,
    Ceil,
    Trunc,
    Round,
}

impl FloatLane {
    fn stem(self) -> &'static str {
        match self {
            FloatLane::Abs => labels::LL_INTR_FABS,
            FloatLane::Sqrt => labels::LL_INTR_SQRT,
            FloatLane::Floor => labels::LL_INTR_FLOOR,
            FloatLane::Ceil => labels::LL_INTR_CEIL,
            FloatLane::Trunc => labels::LL_INTR_TRUNC,
            FloatLane::Round => labels::LL_INTR_ROUND,
        }
    }

    fn label(self) -> &'static str {
        match self {
            FloatLane::Abs => labels::LL_VEC_ABS,
            FloatLane::Sqrt => labels::LL_VEC_SQRT,
            FloatLane::Floor => labels::LL_VEC_FLOOR,
            FloatLane::Ceil => labels::LL_VEC_CEIL,
            FloatLane::Trunc => labels::LL_VEC_TRUNC,
            FloatLane::Round => labels::LL_VEC_ROUND,
        }
    }
}

/// `v.<op>()` for a float lane op that is one intrinsic.
pub(in crate::vector_builtins) fn lower_unary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    op: FloatLane,
) -> Result<Value<'ctx>, CodegenError> {
    let [operand] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };

    let v = lower_vector(cg, operand)?;
    let call = CallArgs::new().and(v);
    let out = call_lane_intrinsic(cg, op.stem(), shape, call, op.label())?;
    Ok(out.into())
}

/// `a.laneMin(b)` / `a.laneMax(b)` on float lanes: the scalar rule applied
/// lane by lane, the pairing the reduction tree also steps through.
pub(in crate::vector_builtins) fn lower_extremum<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
    end: Extremum,
) -> Result<Value<'ctx>, CodegenError> {
    let (a, b) = two_operands(cg, args)?;
    let flags = fast_math::flags_for(cg.current_fp_mode());
    let label = match end {
        Extremum::Min => labels::LL_VEC_LANE_MIN,
        Extremum::Max => labels::LL_VEC_LANE_MAX,
    };

    let picked: Vector<'ctx> = cg.ir().combine_lanes(a, b, end.lane_fold(), flags, label)?;
    Ok(picked.into())
}
