//! Bit intrinsics — `cttz_iN` / `ctlz_iN` / `popcnt_iN` (counts),
//! `bitreverse_i64` / `bswap_i64` (permutations), `rotl_i64` /
//! `rotr_i64` (rotates).
//!
//! Each lowers to a single LLVM intrinsic (`@llvm.cttz` / `@llvm.ctlz`
//! / `@llvm.ctpop` / `@llvm.bitreverse` / `@llvm.bswap` / `@llvm.fshl`
//! / `@llvm.fshr`). LLVM further lowers those to one native
//! instruction (`tzcnt` / `lzcnt` / `popcnt` / `rbit` / `bswap` /
//! `rol` / `ror` on the targets that have them) whenever the target
//! features allow it.
//!
//! The stdlib's `trailingZeros*` / `leadingZeros*` / `popCount*` /
//! `bitReverse64` / `byteSwap64` / `rotateLeft64` / `rotateRight64`
//! wrappers route through these so LLVM's loop-idiom recogniser
//! doesn't have to recover the intrinsic from a pure-Axle body
//! (which it doesn't at -O3 — the bit-reverse loop instead
//! auto-vectorises into an AVX-512 `or`-reduction tree — and which is
//! paid in full at -O0 / -O1).
//!
//! `is_zero_poison` is `false` on `cttz` / `ctlz` so `cttz(0)`
//! returns the bit width — matching the wrapper contract the
//! stdlib documents.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_hir::HirExpr;
use inkwell::types::{BasicType, IntType};
use inkwell::values::{BasicValueEnum, IntValue};

/// `abs(x)` → `@llvm.abs.iN` with `is_int_min_poison = false`. The
/// peephole that synthesises this builtin only fires for `srem` with
/// a positive literal divisor, so the result range `[-(c-1), c-1]`
/// never reaches `INT_MIN` and the poison flag is trivially safe.
///
/// Lives here beside the other integer intrinsics (`cttz` / `ctlz` /
/// `ctpop` / …) rather than in the builtin dispatcher, whose job is
/// only routing.
pub(super) fn lower_abs<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (exactly one arg) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(1)` check before this lowering runs.
    let lowered = cg.lower_expr(&args[0])?;
    let int_v = expect_int(lowered, "abs: operand is an integer")?;
    let int_ty = int_v.get_type();
    let bits = int_ty.get_bit_width();
    if !matches!(bits, 8 | 16 | 32 | 64) {
        return Err(internal_err(msg::SREM_ABS_UNSUPPORTED_TY));
    }
    let intrinsic_name = labels::ll_abs_intrinsic(bits);
    let bool_ty = cg.context.bool_type();
    let fn_ty = int_ty.fn_type(&[int_ty.into(), bool_ty.into()], false);
    let func = cg.declare_runtime_fn(&intrinsic_name, fn_ty)?;
    let is_int_min_poison = bool_ty.const_zero();
    let site = cg.ir().call(
        func,
        &[int_v.into(), is_int_min_poison.into()],
        labels::LL_ABS,
    )?;
    crate::hir_codegen::ctx::llvm_helpers::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::LLVM_ABS_NO_VALUE))
}

pub(super) fn lower_cttz_i32<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i32_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_cttz_intrinsic(int_ty.get_bit_width()),
        int_ty,
        true,
    )
}

pub(super) fn lower_cttz_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_cttz_intrinsic(int_ty.get_bit_width()),
        int_ty,
        true,
    )
}

pub(super) fn lower_ctlz_i32<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i32_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_ctlz_intrinsic(int_ty.get_bit_width()),
        int_ty,
        true,
    )
}

pub(super) fn lower_ctlz_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_ctlz_intrinsic(int_ty.get_bit_width()),
        int_ty,
        true,
    )
}

pub(super) fn lower_popcnt_i32<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i32_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_ctpop_intrinsic(int_ty.get_bit_width()),
        int_ty,
        false,
    )
}

pub(super) fn lower_popcnt_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_ctpop_intrinsic(int_ty.get_bit_width()),
        int_ty,
        false,
    )
}

pub(super) fn lower_bitreverse_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_bitreverse_intrinsic(int_ty.get_bit_width()),
        int_ty,
        false,
    )
}

pub(super) fn lower_bswap_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_unary_intrinsic(
        cg,
        args,
        &labels::ll_bswap_intrinsic(int_ty.get_bit_width()),
        int_ty,
        false,
    )
}

pub(super) fn lower_rotl_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_funnel_rotate(
        cg,
        args,
        &labels::ll_fshl_intrinsic(int_ty.get_bit_width()),
        int_ty,
    )
}

pub(super) fn lower_rotr_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = cg.context.i64_type();
    lower_funnel_rotate(
        cg,
        args,
        &labels::ll_fshr_intrinsic(int_ty.get_bit_width()),
        int_ty,
    )
}

/// Lower a rotate to a funnel-shift intrinsic: `rotl(x, n) =
/// fshl(x, x, n)`, `rotr(x, n) = fshr(x, x, n)`. The stdlib wrappers
/// type the value `i64` and the rotate count `i32`; the funnel-shift
/// intrinsic is monomorphic, so the count is zero-extended to the
/// value width. `fshl` / `fshr` take the shift modulo the bit width,
/// which reproduces the wrappers' `n & 63` semantics — including the
/// `n = 0` and `n = 64` edge cases (`rotl(x, 64) == rotl(x, 0) == x`)
/// the pure-Axle bodies special-cased by hand.
fn lower_funnel_rotate<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
    intrinsic: &str,
    int_ty: IntType<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (value + rotate count) is guaranteed by the builtin
    // dispatcher's `Arity::Exact(2)` check before this lowering runs.
    let value = check_intrinsic_width(cg.lower_int(&args[0])?, int_ty, intrinsic)?;
    let intrinsic_bits = int_ty.get_bit_width();
    // The wrapper's rotate count is i32; the funnel-shift intrinsic is
    // monomorphic on the value width, so bring the count to that width.
    // Zero-extend (the count is a small non-negative rotate amount) and
    // let the intrinsic's mod-width reduction handle any value.
    let raw_count = cg.lower_int(&args[1])?;
    let count = if raw_count.get_type().get_bit_width() == intrinsic_bits {
        raw_count
    } else {
        cg.mcg
            .builder
            .build_int_z_extend(raw_count, int_ty, labels::LL_NOOP)?
    };
    let fn_ty = int_ty.fn_type(
        &[
            int_ty.as_basic_type_enum().into(),
            int_ty.as_basic_type_enum().into(),
            int_ty.as_basic_type_enum().into(),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(intrinsic, fn_ty)?;
    let site = cg.ir().call(
        func,
        &[value.into(), value.into(), count.into()],
        labels::LL_NOOP,
    )?;
    cg.call_basic_value(site, msg::bit_intrinsic_no_value(intrinsic))
}

/// Shared body: one arg, optional trailing `is_zero_poison` bool
/// (`cttz` / `ctlz` need it ; `ctpop` does not). Declare-or-reuse
/// the LLVM intrinsic by symbol name.
fn lower_unary_intrinsic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
    intrinsic: &str,
    int_ty: IntType<'ctx>,
    needs_is_zero_poison: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (exactly one arg) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(1)` check before this lowering runs.
    // The LLVM intrinsic is monomorphic on width. Sema's
    // implicit-widening cast already brings the operand to the exact
    // width (`cttz_i32` types its arg `i32`, `cttz_i64` types it
    // `i64`), so the operand width must equal the intrinsic width
    // here. A widen at this point would be wrong for `ctlz` — zext
    // pads the high bits with zeros, inflating the leading-zero count —
    // so a mismatch is surfaced as a sema↔codegen drift, never patched.
    let arg = check_intrinsic_width(cg.lower_int(&args[0])?, int_ty, intrinsic)?;
    let fn_ty = if needs_is_zero_poison {
        int_ty.fn_type(
            &[
                int_ty.as_basic_type_enum().into(),
                cg.context.bool_type().as_basic_type_enum().into(),
            ],
            false,
        )
    } else {
        int_ty.fn_type(&[int_ty.as_basic_type_enum().into()], false)
    };
    let func = cg.declare_runtime_fn(intrinsic, fn_ty)?;
    let call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = if needs_is_zero_poison {
        vec![arg.into(), cg.context.bool_type().const_zero().into()]
    } else {
        vec![arg.into()]
    };
    let site = cg.ir().call(func, &call_args, labels::LL_NOOP)?;
    cg.call_basic_value(site, msg::bit_intrinsic_no_value(intrinsic))
}

/// Verify a lowered operand's width equals the monomorphic intrinsic's
/// width and return it typed. The LLVM bit intrinsics are monomorphic on
/// width, and sema's implicit-widening cast brings the operand to the
/// exact width upstream, so a mismatch here is a sema↔codegen drift —
/// surfaced as an internal error, never silently patched (a zext would
/// inflate `ctlz`'s leading-zero count). Shared by the rotate and the
/// count/permute lowerers so the guard lives once.
fn check_intrinsic_width<'ctx>(
    value: IntValue<'ctx>,
    int_ty: IntType<'ctx>,
    intrinsic: &str,
) -> Result<IntValue<'ctx>, CodegenError> {
    let value_bits = value.get_type().get_bit_width();
    let intrinsic_bits = int_ty.get_bit_width();
    if value_bits != intrinsic_bits {
        return Err(internal_err(msg::bit_intrinsic_width_mismatch(
            intrinsic,
            value_bits,
            intrinsic_bits,
        )));
    }
    Ok(value)
}
