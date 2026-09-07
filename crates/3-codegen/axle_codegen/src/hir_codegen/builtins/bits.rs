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

/// Which bit intrinsic a lowering row asks for.
///
/// A `u8` because a const generic parameter may be an integer and not an
/// enum, and the ten wrappers this replaces differed in exactly this and the
/// width. Named constants rather than bare numbers at the registration rows:
/// `lower_bit_intrinsic::<CTTZ, 32>` says which intrinsic, where a `0` would
/// have said only that somebody counted.
pub(super) mod family {
    /// `llvm.cttz` — count trailing zeros, `is_zero_poison = false`.
    pub(in crate::hir_codegen::builtins) const CTTZ: u8 = 0;
    /// `llvm.ctlz` — count leading zeros, `is_zero_poison = false`.
    pub(in crate::hir_codegen::builtins) const CTLZ: u8 = 1;
    /// `llvm.ctpop` — population count; takes no poison flag.
    pub(in crate::hir_codegen::builtins) const CTPOP: u8 = 2;
    /// `llvm.bitreverse` — reverse the bit order.
    pub(in crate::hir_codegen::builtins) const BITREVERSE: u8 = 3;
    /// `llvm.bswap` — reverse the byte order.
    pub(in crate::hir_codegen::builtins) const BSWAP: u8 = 4;
    /// `llvm.fshl` — funnel shift left, the rotate-left lowering.
    pub(in crate::hir_codegen::builtins) const FSHL: u8 = 5;
    /// `llvm.fshr` — funnel shift right, the rotate-right lowering.
    pub(in crate::hir_codegen::builtins) const FSHR: u8 = 6;
}

/// One lowering for every `(family, width)` the bit builtins name.
///
/// Ten functions stood here, each twelve lines and each differing from its
/// neighbour in three things: the width, which `labels::ll_*_intrinsic`
/// factory names the symbol, and whether the intrinsic takes the
/// `is_zero_poison` flag. Written out, the differences were the part a reader
/// had to diff two functions to find; as a table they are the part they read
/// first — and the registration rows in [`super`] now name the width and the
/// family instead of encoding them in a function name.
///
/// The parameters are const generics because a `LowerFn` row is a plain `fn`
/// pointer with nowhere to carry data: `lower_bit_intrinsic::<CTTZ, 32>` is
/// one, a closure over `(CTTZ, 32)` is not.
///
/// # Errors
/// Propagates the shared body's: an operand whose width is not `BITS` is a
/// sema ↔ codegen drift (see [`check_intrinsic_width`]), and an intrinsic
/// call that yields no value is an internal error.
pub(super) fn lower_bit_intrinsic<'ctx, 'hir, const FAMILY: u8, const BITS: u32>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = match BITS {
        32 => cg.context.i32_type(),
        _ => cg.context.i64_type(),
    };
    // The symbol and the width come from the same two constants the row named,
    // so a name saying `.i32` beside a signature built at 64 bits is not a
    // shape this can take.
    let symbol = match FAMILY {
        family::CTTZ => labels::ll_cttz_intrinsic(BITS),
        family::CTLZ => labels::ll_ctlz_intrinsic(BITS),
        family::CTPOP => labels::ll_ctpop_intrinsic(BITS),
        family::BITREVERSE => labels::ll_bitreverse_intrinsic(BITS),
        family::BSWAP => labels::ll_bswap_intrinsic(BITS),
        family::FSHL => labels::ll_fshl_intrinsic(BITS),
        _ => labels::ll_fshr_intrinsic(BITS),
    };
    match FAMILY {
        // A rotate is a funnel shift over the value twice, with the count as
        // the third operand — a different arity, so a different body.
        family::FSHL | family::FSHR => lower_funnel_rotate(cg, args, &symbol, int_ty),
        // `cttz` / `ctlz` carry the `is_zero_poison` flag; `ctpop` and the two
        // permutations do not.
        _ => lower_unary_intrinsic(
            cg,
            args,
            &symbol,
            int_ty,
            matches!(FAMILY, family::CTTZ | family::CTLZ),
        ),
    }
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
        cg.ir().int_z_extend(raw_count, int_ty, labels::LL_NOOP)?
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
