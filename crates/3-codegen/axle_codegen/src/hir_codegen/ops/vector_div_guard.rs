//! Lane-wise divisor guard for vector `Div` / `Mod`.
//!
//! The scalar `emit_signed_div_guard` (in [`super::div_guard`]) lifted
//! lane-wise: a per-lane "bad divisor" `<N x i1>` mask, folded to one `i1` via
//! `llvm.vector.reduce.or` and routed through the shared `emit_runtime_guard`
//! abort, so an integer vector `/` `%` never produces the poison lane its
//! scalar counterpart would have trapped on. Float lanes follow IEEE-754 and
//! take no guard.

use axle_hir::{HirType, ScalarSignedness};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::ir::{Cond, Vector};
use axle_codegen_llvm_kernel::widths::SignFill;
use axle_codegen_llvm_kernel::{downcast, module};

use super::arith::ArithOperands;
use super::guard_msg;
use crate::error::{self, msg, CodegenError};
use crate::hir_codegen::runtime_call::{emit_runtime_guard, GuardLabels};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Emits the divisor guard for an integer vector `Div` / `Mod`. Signed lanes
/// trap a zero divisor and the `INT_MIN / -1` lane; unsigned lanes trap a zero
/// divisor only, since the signed overflow check would wrongly abort valid
/// unsigned operands like `255 / 255`.
pub(super) fn emit_vector_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Vector<'ctx>>,
    signedness: ScalarSignedness,
) -> Result<(), CodegenError> {
    let divisor_ty = operands.rhs.repr();
    let zero = divisor_ty.const_zero();
    let r_is_zero =
        cg.ir()
            .vector_int_compare(IntCmp::Eq, operands.rhs, zero, labels::LL_VDIV_GUARD_RZERO)?;
    if signedness.is_signed() {
        let bad_lanes = signed_lane_traps(cg, operands, r_is_zero)?;
        return abort_if_any_lane(cg, bad_lanes, guard_msg::VEC_DIV_ZERO_OR_OVERFLOW);
    }
    abort_if_any_lane(cg, r_is_zero, guard_msg::VEC_DIV_ZERO)
}

/// The lanes a signed division traps on: a zero divisor, or the
/// `INT_MIN / -1` pair whose quotient is not representable.
fn signed_lane_traps<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Vector<'ctx>>,
    r_is_zero: Vector<'ctx>,
) -> Result<Vector<'ctx>, CodegenError> {
    let ArithOperands {
        lhs: dividend,
        rhs: divisor,
        ..
    } = operands;
    let vec_ty = divisor.repr();
    let elem = downcast::expect_int_type(
        vec_ty.element(),
        "signed vector div guard lane type is an integer",
    )?;
    let neg_one = vec_ty.splat(elem.const_all_ones());
    let int_min_bits = HirType::int_min_u64(elem.bits());
    let int_min = vec_ty.splat(cg.ir().const_bits(elem, int_min_bits, SignFill::Zeroed));
    let r_is_neg_one =
        cg.ir()
            .vector_int_compare(IntCmp::Eq, divisor, neg_one, labels::LL_VDIV_GUARD_RNEG1)?;
    let l_is_min =
        cg.ir()
            .vector_int_compare(IntCmp::Eq, dividend, int_min, labels::LL_VDIV_GUARD_LMIN)?;
    let overflows = cg
        .ir()
        .and(r_is_neg_one, l_is_min, labels::LL_VDIV_GUARD_OVF)?;
    Ok(cg
        .ir()
        .or(r_is_zero, overflows, labels::LL_VDIV_GUARD_BAD)?)
}

/// Branches to the abort block when any lane of `bad_lanes` is set.
fn abort_if_any_lane<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad_lanes: Vector<'ctx>,
    message: &str,
) -> Result<(), CodegenError> {
    let any_bad = any_lane_set(cg, bad_lanes)?;
    let labels = GuardLabels {
        panic: labels::LL_VDIV_GUARD_PANIC,
        ok: labels::LL_VDIV_GUARD_OK,
        abort: labels::LL_VDIV_GUARD_ABORT,
    };
    emit_runtime_guard(cg, any_bad, labels, message)
}

/// Folds `<N x i1>` to one `i1` through `llvm.vector.reduce.or.vNi1`.
fn any_lane_set<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad_lanes: Vector<'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    let intrinsic_name = labels::ll_reduce_or_i1_intrinsic(bad_lanes.repr().lanes());
    let bool_ty = cg.ir().bool_type();
    let args = CallArgs::new().and(bad_lanes);
    let signature = args.fn_type(bool_ty)?;
    let reduce = module::get_or_declare_fn(&cg.mcg.module, &intrinsic_name, signature)?;
    let site = cg.ir().call(reduce, &args, labels::LL_VDIV_GUARD_ANY)?;
    let folded = downcast::call_site_basic(site)
        .ok_or_else(|| error::internal_err(msg::VECTOR_DIV_GUARD_NO_REDUCE_VALUE))?;
    let any = downcast::expect_int(folded, "vector.reduce.or fold produces an i1 integer")?;
    Ok(Cond::assume(any))
}
