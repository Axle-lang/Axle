//! Lane-wise divisor guard for vector `Div` / `Mod`.
//!
//! The scalar `emit_signed_div_guard` / `emit_float_div_guard` (in
//! [`super::div_guard`]) lifted lane-wise: a per-lane "bad divisor" `<N x i1>`
//! mask, folded to one `i1` via `llvm.vector.reduce.or` and routed through the
//! shared `emit_runtime_guard` abort, so a vector `/` `%` never produces the
//! poison / `±Inf` lane its scalar counterpart would have trapped on.

use axle_hir::{HirType, ScalarSignedness};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::{FloatCmp, IntCmp};
use axle_codegen_kernel::ir::{Cond, Vector};
use axle_codegen_kernel::widths::SignFill;
use axle_codegen_kernel::{downcast, module};

use super::arith::ArithOperands;
use super::guard_msg;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::runtime_call::{emit_runtime_guard, GuardLabels};
use crate::hir_codegen::ProgramCodegen;
use crate::{error, labels};

/// Emits the divisor guard for a vector `Div` / `Mod`. Float and signed-int
/// lanes trap a zero divisor (signed also the `INT_MIN / -1` lane); unsigned
/// lanes trap a zero divisor only, since the signed overflow check would
/// wrongly abort valid unsigned operands like `255 / 255`.
pub(super) fn emit_vector_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Vector<'ctx>>,
    signedness: ScalarSignedness,
) -> Result<(), CodegenError> {
    let ArithOperands {
        lhs: lv, rhs: rv, ..
    } = operands;
    let vec_ty = rv.repr();
    let lanes = vec_ty.lanes();
    let (bad_vec, panic_msg) = if vec_ty.element().as_float().is_some() {
        let zero = vec_ty.const_zero();
        let bad =
            cg.ir()
                .vector_float_compare(FloatCmp::Eq, rv, zero, labels::LL_VDIV_GUARD_RZERO)?;
        (bad, guard_msg::VEC_FLOAT_DIV)
    } else {
        let zero = vec_ty.const_zero();
        let r_is_zero =
            cg.ir()
                .vector_int_compare(IntCmp::Eq, rv, zero, labels::LL_VDIV_GUARD_RZERO)?;
        if !signedness.is_signed() {
            (r_is_zero, guard_msg::VEC_UNSIGNED_DIV)
        } else {
            let elem = downcast::expect_int_type(
                vec_ty.element(),
                "signed vector div guard lane type is an integer",
            )?;
            let neg_one = vec_ty.splat(elem.const_all_ones());
            let int_min = vec_ty.splat(cg.ir().const_bits(
                elem,
                HirType::int_min_u64(elem.bits()),
                SignFill::Zeroed,
            ));

            let r_is_neg_one =
                cg.ir()
                    .vector_int_compare(IntCmp::Eq, rv, neg_one, labels::LL_VDIV_GUARD_RNEG1)?;
            let l_is_min =
                cg.ir()
                    .vector_int_compare(IntCmp::Eq, lv, int_min, labels::LL_VDIV_GUARD_LMIN)?;
            let overflow = cg
                .ir()
                .and(r_is_neg_one, l_is_min, labels::LL_VDIV_GUARD_OVF)?;
            let bad = cg.ir().or(r_is_zero, overflow, labels::LL_VDIV_GUARD_BAD)?;
            (bad, guard_msg::VEC_SIGNED_DIV)
        }
    };

    // Fold `<N x i1>` to one `i1` via `llvm.vector.reduce.or.vNi1`.
    let intrinsic_name = labels::ll_reduce_or_i1_intrinsic(lanes);
    let bool_ty = cg.ir().bool_type();
    let args = CallArgs::new().and(bad_vec);
    let signature = args.fn_type(bool_ty)?;
    let func = module::get_or_declare_fn(&cg.mcg.module, &intrinsic_name, signature)?;
    let site = cg.ir().call(func, &args, labels::LL_VDIV_GUARD_ANY)?;
    let any_bad = Cond::assume(downcast::expect_int(
        downcast::call_site_basic(site)
            .ok_or_else(|| error::internal_err(msg::VECTOR_DIV_GUARD_NO_REDUCE_VALUE))?,
        "vector.reduce.or fold produces an i1 integer",
    )?);

    emit_runtime_guard(
        cg,
        any_bad,
        GuardLabels {
            panic: labels::LL_VDIV_GUARD_PANIC,
            ok: labels::LL_VDIV_GUARD_OK,
            abort: labels::LL_VDIV_GUARD_ABORT,
        },
        panic_msg,
    )
}
