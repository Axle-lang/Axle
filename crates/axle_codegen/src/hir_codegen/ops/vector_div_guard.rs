//! Lane-wise divisor guard for vector `Div` / `Mod`.
//!
//! Mirrors the scalar `emit_signed_div_guard` / `emit_float_div_guard`
//! (in `arith.rs`) lifted lane-wise: build a per-lane "bad divisor"
//! `<N x i1>` mask, fold it to one `i1` via `llvm.vector.reduce.or`,
//! and route it through the shared `emit_runtime_guard` abort so a
//! vector `/` `%` can never produce the poison / `±Inf` lane its scalar
//! counterpart would have trapped on.

use crate::error::{msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_int;
use inkwell::values::IntValue;

/// Emit the divisor guard for a vector `Div` / `Mod`. The float and
/// signed-int paths trap a zero divisor (and, for signed ints, the
/// `INT_MIN / -1` overflow lane); `signed = false` integer lanes trap a
/// zero divisor only — `INT_MIN / -1` is not UB for `udiv`/`urem`, and
/// the signed overflow check would wrongly abort valid unsigned
/// operands like `255 / 255`.
pub(super) fn emit_vector_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lv: inkwell::values::VectorValue<'ctx>,
    rv: inkwell::values::VectorValue<'ctx>,
    signed: bool,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime::call_builder::emit_runtime_guard;
    use inkwell::{FloatPredicate, IntPredicate};

    let vec_ty = rv.get_type();
    let lanes = vec_ty.get_size();
    let (bad_vec, panic_msg) = if vec_ty.get_element_type().is_float_type() {
        let zero = vec_ty.const_zero();
        let bad = cg.mcg.builder.build_float_compare(
            FloatPredicate::OEQ,
            rv,
            zero,
            labels::LL_VDIV_GUARD_RZERO,
        )?;
        (bad, "vector float division: a lane divisor is zero")
    } else {
        let builder = &cg.mcg.builder;
        let zero = vec_ty.const_zero();
        let r_is_zero =
            builder.build_int_compare(IntPredicate::EQ, rv, zero, labels::LL_VDIV_GUARD_RZERO)?;
        if !signed {
            // `udiv` / `urem` only trap on a zero divisor — `INT_MIN / -1`
            // is not UB for unsigned lanes (those bit patterns are valid
            // values), so a zero-only guard is both sufficient and
            // necessary (the signed overflow lane would abort on valid
            // unsigned operands like `255 / 255`).
            (
                r_is_zero,
                "vector unsigned division: a lane divisor is zero",
            )
        } else {
            let elem = vec_ty.get_element_type().into_int_type();
            let neg_one_lane = elem.const_all_ones();
            let width = elem.get_bit_width();
            let int_min_u64: u64 = if width >= 64 {
                1u64 << 63
            } else {
                1u64 << (width - 1)
            };
            let int_min_lane = elem.const_int(int_min_u64, false);
            let neg_one = splat_int(neg_one_lane, lanes);
            let int_min = splat_int(int_min_lane, lanes);

            let r_is_neg_one = builder.build_int_compare(
                IntPredicate::EQ,
                rv,
                neg_one,
                labels::LL_VDIV_GUARD_RNEG1,
            )?;
            let l_is_min = builder.build_int_compare(
                IntPredicate::EQ,
                lv,
                int_min,
                labels::LL_VDIV_GUARD_LMIN,
            )?;
            let overflow = builder.build_and(r_is_neg_one, l_is_min, labels::LL_VDIV_GUARD_OVF)?;
            let bad = builder.build_or(r_is_zero, overflow, labels::LL_VDIV_GUARD_BAD)?;
            (
                bad,
                "vector signed division: a lane divisor is zero or triggers \
                 INT_MIN / -1 overflow",
            )
        }
    };

    // Fold `<N x i1>` to one `i1` via `llvm.vector.reduce.or.vNi1`.
    let intrinsic_name = labels::ll_reduce_or_i1_intrinsic(lanes);
    let bool_ty = cg.context.bool_type();
    let fn_ty = bool_ty.fn_type(&[bad_vec.get_type().into()], false);
    let func = cg
        .mcg
        .module
        .get_function(&intrinsic_name)
        .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
    let site = cg
        .ir()
        .call(func, &[bad_vec.into()], labels::LL_VDIV_GUARD_ANY)?;
    let any_bad = expect_int(
        crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
            .ok_or_else(|| crate::error::internal_err(msg::VECTOR_DIV_GUARD_NO_REDUCE_VALUE))?,
        "vector.reduce.or fold produces an i1 integer",
    )?;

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
fn splat_int(lane: IntValue<'_>, lanes: u32) -> inkwell::values::VectorValue<'_> {
    let lanes_vec: Vec<IntValue<'_>> = std::iter::repeat_n(lane, lanes as usize).collect();
    inkwell::types::VectorType::const_vector(&lanes_vec)
}
