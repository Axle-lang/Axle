//! Lane-by-lane integer ops: `LaneMin` / `LaneMax` / `Abs` / `AddSaturating` /
//! `SubSaturating` / `LeadingZeros` / `PopCount` through LLVM's lane-generic
//! intrinsics ([`LaneIntrinsic`]), and `MulHigh` / `DotPairs` as the widening
//! arithmetic LLVM's instruction selection recognises.
//!
//! Nothing here names a target instruction. `mulHigh` is written as "extend,
//! multiply, keep the high half", which x86 selects as `pmulhw` / `pmulhuw`;
//! `dotPairs` as "extend, multiply, add the even lanes to the odd ones", which
//! it selects as `pmaddwd`. A target without the instruction gets the same
//! value from the generic expansion — the pattern is the contract, the
//! instruction an outcome `simd_isel_asm` holds.
//!
//! The signedness of every choice (`smin` or `umin`, sign- or zero-extension)
//! is the lane's, read off the shape sema built the call on.

use axle_common::IntBits;
use axle_hir::{HirExpr, VectorShape};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::{Value, Vector};
use axle_codegen_kernel::types::{IntRepr, VectorRepr};
use axle_codegen_kernel::widths::SignFill;
use axle_codegen_kernel::{downcast, module};

use super::{call_intrinsic, vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// A lane-wise op that is one lane-generic LLVM intrinsic.
#[derive(Debug, Clone, Copy)]
pub(super) enum LaneIntrinsic {
    Min,
    Max,
    Abs,
    AddSaturating,
    SubSaturating,
    LeadingZeros,
    PopCount,
}

impl LaneIntrinsic {
    /// The intrinsic's stem for lanes read as `lanes`.
    fn stem(self, lanes: Signedness) -> &'static str {
        match (self, lanes) {
            (LaneIntrinsic::Min, Signedness::Signed) => labels::LL_INTR_SMIN,
            (LaneIntrinsic::Min, Signedness::Unsigned) => labels::LL_INTR_UMIN,
            (LaneIntrinsic::Max, Signedness::Signed) => labels::LL_INTR_SMAX,
            (LaneIntrinsic::Max, Signedness::Unsigned) => labels::LL_INTR_UMAX,
            (LaneIntrinsic::AddSaturating, Signedness::Signed) => labels::LL_INTR_SADD_SAT,
            (LaneIntrinsic::AddSaturating, Signedness::Unsigned) => labels::LL_INTR_UADD_SAT,
            (LaneIntrinsic::SubSaturating, Signedness::Signed) => labels::LL_INTR_SSUB_SAT,
            (LaneIntrinsic::SubSaturating, Signedness::Unsigned) => labels::LL_INTR_USUB_SAT,
            (LaneIntrinsic::Abs, _) => labels::LL_INTR_ABS,
            (LaneIntrinsic::LeadingZeros, _) => labels::LL_INTR_CTLZ,
            (LaneIntrinsic::PopCount, _) => labels::LL_INTR_CTPOP,
        }
    }

    fn label(self) -> &'static str {
        match self {
            LaneIntrinsic::Min => labels::LL_VEC_LANE_MIN,
            LaneIntrinsic::Max => labels::LL_VEC_LANE_MAX,
            LaneIntrinsic::Abs => labels::LL_VEC_ABS,
            LaneIntrinsic::AddSaturating => labels::LL_VEC_ADD_SATURATING,
            LaneIntrinsic::SubSaturating => labels::LL_VEC_SUB_SATURATING,
            LaneIntrinsic::LeadingZeros => labels::LL_VEC_LEADING_ZEROS,
            LaneIntrinsic::PopCount => labels::LL_VEC_POPCOUNT,
        }
    }

    /// How many vector operands the op takes.
    fn operands(self) -> usize {
        match self {
            LaneIntrinsic::Abs | LaneIntrinsic::LeadingZeros | LaneIntrinsic::PopCount => 1,
            LaneIntrinsic::Min
            | LaneIntrinsic::Max
            | LaneIntrinsic::AddSaturating
            | LaneIntrinsic::SubSaturating => 2,
        }
    }

    /// `llvm.abs` and `llvm.ctlz` take a trailing "is poison" flag. Both are
    /// passed `false`, so `INT_MIN` stays `INT_MIN` and a zero lane answers
    /// its width, as the ops promise.
    fn has_poison_flag(self) -> bool {
        matches!(self, LaneIntrinsic::Abs | LaneIntrinsic::LeadingZeros)
    }
}

/// `recv.op(args…)` for an op that is one lane-generic intrinsic.
pub(super) fn lower_intrinsic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    intrinsic: LaneIntrinsic,
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != intrinsic.operands() {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let mut call = CallArgs::new();
    for arg in args {
        call = call.and(lower_vector(cg, arg)?);
    }
    if intrinsic.has_poison_flag() {
        call = call.and(cg.ir().bool_type().const_zero());
    }
    let stem = intrinsic.stem(Signedness::from_signed(shape.elem.is_signed()));
    let out = call_lane_intrinsic(cg, stem, shape, call, intrinsic.label())?;
    Ok(out.into())
}

/// `a.mulHigh(b)`: both operands extended to twice the lane width by the
/// lane's signedness, multiplied exactly there, and the high half kept.
pub(super) fn lower_mul_high<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let (a, b) = two_operands(cg, args)?;
    let bits = shape.elem.bits();
    let lanes = Signedness::from_signed(shape.elem.is_signed());
    let wide = int_lanes(cg, bits * 2, shape.lanes)?;
    let a_wide = extend(cg, a, wide, lanes, labels::LL_VEC_MUL_HIGH_WIDE)?;
    let b_wide = extend(cg, b, wide, lanes, labels::LL_VEC_MUL_HIGH_WIDE)?;
    let product = cg
        .ir()
        .int_mul(a_wide, b_wide, labels::LL_VEC_MUL_HIGH_WIDE)?;
    let shift_lane = int_lane(cg, bits * 2)?;
    let by = wide.splat(
        cg.ir()
            .const_bits(shift_lane, u64::from(bits), SignFill::Zeroed),
    );
    let high = cg
        .ir()
        .right_shift(product, by, Signedness::Unsigned, labels::LL_VEC_MUL_HIGH)?;
    let narrow = vec_llvm_ty(cg, shape)?;
    Ok(cg
        .ir()
        .int_truncate(high, narrow, labels::LL_VEC_MUL_HIGH)?
        .into())
}

/// `a.dotPairs(b)`: lanes sign-extended to the pair-sum width, multiplied,
/// and lane `2i` added to lane `2i + 1`. The sum wraps, as the instruction it
/// selects to does.
pub(super) fn lower_dot_pairs<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let (a, b) = two_operands(cg, args)?;
    let sums = shape
        .pair_sums()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    let wide = int_lanes(cg, sums.elem.bits(), shape.lanes)?;
    let a_wide = cg
        .ir()
        .int_s_extend(a, wide, labels::LL_VEC_DOT_PAIRS_WIDE)?;
    let b_wide = cg
        .ir()
        .int_s_extend(b, wide, labels::LL_VEC_DOT_PAIRS_WIDE)?;
    let products = cg
        .ir()
        .int_mul(a_wide, b_wide, labels::LL_VEC_DOT_PAIRS_WIDE)?;
    let even = every_other_lane(cg, products, sums.lanes, 0, labels::LL_VEC_DOT_PAIRS_EVEN)?;
    let odd = every_other_lane(cg, products, sums.lanes, 1, labels::LL_VEC_DOT_PAIRS_ODD)?;
    Ok(cg.ir().int_add(even, odd, labels::LL_VEC_DOT_PAIRS)?.into())
}

/// Call the `llvm.<stem>` intrinsic overloaded on `shape`'s vector type,
/// answering that same type.
pub(super) fn call_lane_intrinsic<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    stem: &str,
    shape: VectorShape,
    args: CallArgs<'ctx>,
    label: &str,
) -> Result<Vector<'ctx>, CodegenError> {
    let name = module::vector_intrinsic_symbol(stem, shape.lanes, shape.elem.bit_tag());
    let ty = vec_llvm_ty(cg, shape)?;
    let site = call_intrinsic(cg, &name, &args, ty.into(), label)?;
    let value = cg.call_basic_value(site, msg::VECTOR_BUILTIN_NO_BASIC_VALUE)?;
    Ok(downcast::expect_vector(
        value,
        "lane intrinsic answers a vector",
    )?)
}

fn lower_vector<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
) -> Result<Vector<'ctx>, CodegenError> {
    let value = cg.lower_expr(arg)?;
    Ok(downcast::expect_vector(
        value,
        "lane-wise operand is a vector",
    )?)
}

fn two_operands<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
) -> Result<(Vector<'ctx>, Vector<'ctx>), CodegenError> {
    let [a, b] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };
    Ok((lower_vector(cg, a)?, lower_vector(cg, b)?))
}

fn int_lane<'ctx>(cg: &ProgramCodegen<'ctx, '_>, bits: u32) -> Result<IntRepr<'ctx>, CodegenError> {
    cg.types()
        .int_of_width(bits)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))
}

/// `lanes` integer lanes of `bits` bits — the double-width bundle `mulHigh`
/// and `dotPairs` compute in.
fn int_lanes<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    bits: u32,
    lanes: u32,
) -> Result<VectorRepr<'ctx>, CodegenError> {
    let lane = int_lane(cg, bits)?;
    cg.types()
        .vector(lane, lanes)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))
}

fn extend<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Vector<'ctx>,
    to: VectorRepr<'ctx>,
    lanes: Signedness,
    label: &str,
) -> Result<Vector<'ctx>, CodegenError> {
    Ok(match lanes {
        Signedness::Signed => cg.ir().int_s_extend(v, to, label)?,
        Signedness::Unsigned => cg.ir().int_z_extend(v, to, label)?,
    })
}

/// Lanes `first, first + 2, …` of `v`, `count` of them.
fn every_other_lane<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    v: Vector<'ctx>,
    count: u32,
    first: u32,
    label: &str,
) -> Result<Vector<'ctx>, CodegenError> {
    let index = cg.types().int(IntBits::B32);
    let lanes: Vec<_> = (0..count)
        .map(|i| {
            cg.ir()
                .const_bits(index, u64::from(first + 2 * i), SignFill::Zeroed)
        })
        .collect();
    let mask = cg
        .types()
        .vector(index, count)
        .and_then(|ty| ty.const_lanes(&lanes))
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    let unused = v.repr().undef();
    Ok(cg.ir().shuffle_vector(v, unused, mask, label)?)
}
