//! Lane-wise divisor guard for vector `Div` / `Mod`.
//!
//! Mirrors the scalar `emit_signed_div_guard` / `emit_float_div_guard`
//! (in `arith.rs`) lifted lane-wise: build a per-lane "bad divisor"
//! `<N x i1>` mask, fold it to one `i1` via `llvm.vector.reduce.or`,
//! and route it through the shared `emit_runtime_guard` abort so a
//! vector `/` `%` can never produce the poison / `±Inf` lane its scalar
//! counterpart would have trapped on.

use std::iter;

use inkwell::types::VectorType;
use inkwell::values::{IntValue, VectorValue};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::{FloatCmp, IntCmp};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Cond;
use axle_codegen_kernel::module;
use axle_hir::HirType;

use super::guard_msg;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::{error, labels};

/// Emit the divisor guard for a vector `Div` / `Mod`. The float and
/// signed-int paths trap a zero divisor (and, for signed ints, the
/// `INT_MIN / -1` overflow lane); `signed = false` integer lanes trap a
/// zero divisor only — `INT_MIN / -1` is not UB for `udiv`/`urem`, and
/// the signed overflow check would wrongly abort valid unsigned
/// operands like `255 / 255`.
pub(super) fn emit_vector_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lv: VectorValue<'ctx>,
    rv: VectorValue<'ctx>,
    signed: bool,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let vec_ty = rv.get_type();
    let lanes = vec_ty.get_size();
    let (bad_vec, panic_msg) = if vec_ty.get_element_type().is_float_type() {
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
        if !signed {
            // `udiv` / `urem` only trap on a zero divisor — `INT_MIN / -1`
            // is not UB for unsigned lanes (those bit patterns are valid
            // values), so a zero-only guard is both sufficient and
            // necessary (the signed overflow lane would abort on valid
            // unsigned operands like `255 / 255`).
            (r_is_zero, guard_msg::VEC_UNSIGNED_DIV)
        } else {
            let elem = downcast::expect_int_type(
                vec_ty.get_element_type(),
                "signed vector div guard lane type is an integer",
            )?;
            let neg_one_lane = cg.ir().const_all_ones(elem);
            let width = elem.get_bit_width();
            let int_min_lane = cg
                .ir()
                .const_int_of(elem, HirType::int_min_u64(width), false);
            let neg_one = splat_int(neg_one_lane, lanes);
            let int_min = splat_int(int_min_lane, lanes);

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
    let signature = args.fn_type(bool_ty.into())?;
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
        labels::LL_VDIV_GUARD_PANIC,
        labels::LL_VDIV_GUARD_OK,
        labels::LL_VDIV_GUARD_ABORT,
        panic_msg,
    )
}

/// Build a `<lanes x iN>` constant vector with every lane set to
/// `lane` — the splat shape the guard's compare operands need.
fn splat_int(lane: IntValue<'_>, lanes: u32) -> VectorValue<'_> {
    let lanes_vec: Vec<IntValue<'_>> = iter::repeat_n(lane, lanes as usize).collect();
    VectorType::const_vector(&lanes_vec)
}
