//! Bit-counting intrinsics — `cttz_iN` / `ctlz_iN` / `popcnt_iN`.
//!
//! Each lowers to a single `@llvm.cttz` / `@llvm.ctlz` / `@llvm.ctpop`
//! call. LLVM further lowers those to one native instruction
//! (`tzcnt` / `lzcnt` / `popcnt` on x86 with BMI1/POPCNT, `clz` /
//! `rbit+clz` on ARM, …) whenever the target features allow it.
//!
//! The stdlib's `trailingZeros*` / `leadingZeros*` / `popCount*`
//! wrappers route through these so LLVM's loop-idiom recogniser
//! doesn't have to recover the intrinsic from a pure-Axle
//! for-loop body (which it doesn't at -O3, leaving a `testb`
//! chain in every SwissTable probe).
//!
//! `is_zero_poison` is `false` on `cttz` / `ctlz` so `cttz(0)`
//! returns the bit width — matching the wrapper contract the
//! stdlib documents.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::HirExpr;
use inkwell::types::{BasicType, IntType};
use inkwell::values::BasicValueEnum;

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
    if args.len() != 1 {
        return Err(internal_err(msg::bit_intrinsic_arity(
            intrinsic,
            args.len(),
        )));
    }
    let raw = cg.lower_expr(&args[0])?.into_int_value();
    // The LLVM intrinsic is monomorphic on width. Sema's
    // implicit-widening cast already brings the operand to the exact
    // width (`cttz_i32` types its arg `i32`, `cttz_i64` types it
    // `i64`), so the operand width must equal the intrinsic width
    // here. A widen at this point would be wrong for `ctlz` — zext
    // pads the high bits with zeros, inflating the leading-zero count —
    // so a mismatch is surfaced as a sema↔codegen drift, never patched.
    let operand_bits = raw.get_type().get_bit_width();
    let intrinsic_bits = int_ty.get_bit_width();
    if operand_bits != intrinsic_bits {
        return Err(internal_err(msg::bit_intrinsic_width_mismatch(
            intrinsic,
            operand_bits,
            intrinsic_bits,
        )));
    }
    let arg = raw;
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
    let site = cg
        .mcg
        .builder
        .build_call(func, &call_args, labels::LL_NOOP)?;
    cg.call_basic_value(site, msg::bit_intrinsic_no_value(intrinsic))
}
