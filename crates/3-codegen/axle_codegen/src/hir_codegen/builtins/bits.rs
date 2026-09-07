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
use inkwell::context::Context;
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
/// enum (`adt_const_params` is unstable), and the ten wrappers this replaces
/// differed in exactly this and the width. Named constants rather than bare
/// numbers at the registration rows: `lower_bit_intrinsic::<CTTZ, 32>` says
/// which intrinsic, where a `0` would have said only that somebody counted.
pub(super) mod family {
    /// `llvm.cttz` — count trailing zeros; carries the `is_zero_poison`
    /// operand, which this back end always passes `false` (see the module
    /// doc for the wrapper contract that pins the value).
    pub(in crate::hir_codegen::builtins) const CTTZ: u8 = 0;
    /// `llvm.ctlz` — count leading zeros; carries the `is_zero_poison`
    /// operand, same value and same reason as [`CTTZ`].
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

/// How an intrinsic's operand list is shaped — the one thing that differs
/// between the families beyond the symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperandShape {
    /// One operand plus the trailing `is_zero_poison` flag — `cttz` / `ctlz`.
    UnaryPoisonFlagged,
    /// One operand and nothing else — `ctpop`, `bitreverse`, `bswap`.
    Unary,
    /// Value, value, count — a rotate lowered as a funnel shift.
    FunnelRotate,
}

/// One `(family, width)` resolved: the LLVM symbol, the type its signature is
/// built at, and the operand shape.
///
/// The three travel together because they are one decision, and keeping them
/// apart is what let a symbol naming one width sit beside a signature built at
/// another.
struct BitIntrinsicRow<'ctx> {
    symbol: String,
    int_ty: IntType<'ctx>,
    shape: OperandShape,
}

impl<'ctx> BitIntrinsicRow<'ctx> {
    /// The row for `(family, bits)`, or `None` when the table names no such
    /// pair.
    ///
    /// Both matches are **total**: an unknown width and an unknown family both
    /// leave without a row rather than defaulting to one. A default here is
    /// the mistake the shape invites — picking `i64` for an unnamed width mints
    /// `llvm.cttz.i16` against a 64-bit signature, which LLVM reports only at
    /// `module.verify()`, far from the registration row that asked for it.
    fn of(context: &'ctx Context, family: u8, bits: u32) -> Option<Self> {
        let int_ty = match bits {
            32 => context.i32_type(),
            64 => context.i64_type(),
            _ => return None,
        };
        let (symbol, shape) = match family {
            family::CTTZ => (
                labels::ll_cttz_intrinsic(bits),
                OperandShape::UnaryPoisonFlagged,
            ),
            family::CTLZ => (
                labels::ll_ctlz_intrinsic(bits),
                OperandShape::UnaryPoisonFlagged,
            ),
            family::CTPOP => (labels::ll_ctpop_intrinsic(bits), OperandShape::Unary),
            family::BITREVERSE => (labels::ll_bitreverse_intrinsic(bits), OperandShape::Unary),
            family::BSWAP => (labels::ll_bswap_intrinsic(bits), OperandShape::Unary),
            family::FSHL => (labels::ll_fshl_intrinsic(bits), OperandShape::FunnelRotate),
            family::FSHR => (labels::ll_fshr_intrinsic(bits), OperandShape::FunnelRotate),
            _ => return None,
        };
        Some(Self {
            symbol,
            int_ty,
            shape,
        })
    }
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
/// one, a closure over `(CTTZ, 32)` is not. The cost of that is a `u8` where
/// an enum belongs, and [`BitIntrinsicRow::of`] is what pays it back: the pair
/// is validated once, at the top, instead of each of its two halves defaulting
/// independently further down.
///
/// # Errors
/// [`msg::bit_intrinsic_unknown_row`] when the row names a pair the table has
/// no entry for. Otherwise the shared body's: an operand whose width is not
/// `BITS` is a sema ↔ codegen drift (see [`check_intrinsic_width`]), and an
/// intrinsic call that yields no value is an internal error.
pub(super) fn lower_bit_intrinsic<'ctx, 'hir, const FAMILY: u8, const BITS: u32>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let row = BitIntrinsicRow::of(cg.context, FAMILY, BITS)
        .ok_or_else(|| internal_err(msg::bit_intrinsic_unknown_row(FAMILY, BITS)))?;
    match row.shape {
        // A rotate is a funnel shift over the value twice, with the count as
        // the third operand — a different arity, so a different body.
        OperandShape::FunnelRotate => lower_funnel_rotate(cg, args, &row.symbol, row.int_ty),
        OperandShape::UnaryPoisonFlagged => {
            lower_unary_intrinsic(cg, args, &row.symbol, row.int_ty, true)
        }
        OperandShape::Unary => lower_unary_intrinsic(cg, args, &row.symbol, row.int_ty, false),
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

#[cfg(test)]
mod tests {
    use super::family::{BITREVERSE, BSWAP, CTLZ, CTPOP, CTTZ, FSHL, FSHR};
    use super::{BitIntrinsicRow, OperandShape};
    use inkwell::context::Context;

    /// The `(family, width)` pairs the registration rows in [`super::super`]
    /// name today.
    ///
    /// Restated rather than read: a row is a `LowerFn` pointer, and its two
    /// const generics are erased into it, so nothing can recover the pair from
    /// the table. A row added there and left out here is therefore untested by
    /// *this* file — what catches it is the exact-call-text IR test each
    /// builtin already carries in [`super::super`], which is the end-to-end
    /// half. These are the properties that hold for the table as a table.
    const REGISTERED: &[(u8, u32)] = &[
        (CTTZ, 32),
        (CTTZ, 64),
        (CTLZ, 32),
        (CTLZ, 64),
        (CTPOP, 32),
        (CTPOP, 64),
        (BITREVERSE, 64),
        (BSWAP, 64),
        (FSHL, 64),
        (FSHR, 64),
    ];

    /// The symbol names the width the signature is built at.
    ///
    /// This is the property the const-generic table exists to hold, and the
    /// one a `_ => i64_type()` default silently broke: it would mint
    /// `llvm.cttz.i16` against a 64-bit signature, which LLVM reports only at
    /// `module.verify()`, far from the row that asked for it.
    #[test]
    fn test_every_registered_row_names_the_width_its_signature_is_built_at() {
        let ctx = Context::create();
        for &(family, bits) in REGISTERED {
            let row = BitIntrinsicRow::of(&ctx, family, bits)
                .unwrap_or_else(|| panic!("family {family} at i{bits} is a registered row"));
            assert_eq!(
                row.int_ty.get_bit_width(),
                bits,
                "family {family}: the signature width must be the one the row named"
            );
            assert!(
                row.symbol.ends_with(&format!(".i{bits}")),
                "family {family}: symbol {} must name width i{bits}",
                row.symbol
            );
        }
    }

    /// No two families answer to the same symbol at one width — the check that
    /// a copy-pasted `labels::ll_*_intrinsic` row would fail.
    #[test]
    fn test_registered_rows_have_pairwise_distinct_symbols() {
        let ctx = Context::create();
        let mut seen: Vec<String> = Vec::new();
        for &(family, bits) in REGISTERED {
            let row = BitIntrinsicRow::of(&ctx, family, bits)
                .unwrap_or_else(|| panic!("family {family} at i{bits} is a registered row"));
            assert!(
                !seen.contains(&row.symbol),
                "family {family} at i{bits} reuses symbol {}",
                row.symbol
            );
            seen.push(row.symbol);
        }
    }

    /// Only `cttz` / `ctlz` carry the `is_zero_poison` operand; threading it
    /// through `ctpop` would be an arity mismatch LLVM accepts at declaration.
    #[test]
    fn test_only_the_counting_families_carry_the_poison_operand() {
        let ctx = Context::create();
        let shape = |family: u8, bits: u32| {
            BitIntrinsicRow::of(&ctx, family, bits)
                .unwrap_or_else(|| panic!("family {family} at i{bits} is a registered row"))
                .shape
        };
        assert_eq!(shape(CTTZ, 32), OperandShape::UnaryPoisonFlagged);
        assert_eq!(shape(CTLZ, 64), OperandShape::UnaryPoisonFlagged);
        assert_eq!(shape(CTPOP, 32), OperandShape::Unary);
        assert_eq!(shape(BITREVERSE, 64), OperandShape::Unary);
        assert_eq!(shape(BSWAP, 64), OperandShape::Unary);
        assert_eq!(shape(FSHL, 64), OperandShape::FunnelRotate);
        assert_eq!(shape(FSHR, 64), OperandShape::FunnelRotate);
    }

    /// A width the table does not name yields no row at all.
    ///
    /// Fails without the fix: the width match answered `i64` for anything but
    /// 32, so `(CTTZ, 16)` produced a row whose symbol said `.i16`.
    #[test]
    fn test_an_unnamed_width_yields_no_row() {
        let ctx = Context::create();
        for bits in [1, 8, 16, 128] {
            assert!(
                BitIntrinsicRow::of(&ctx, CTTZ, bits).is_none(),
                "i{bits} is not a width this table names — it must refuse, not default"
            );
        }
    }

    /// A family constant the table does not name yields no row.
    ///
    /// Fails without the fix: the family match ended in a wildcard that
    /// answered `fshr`, so any unnamed constant lowered as a rotate.
    #[test]
    fn test_an_unnamed_family_yields_no_row() {
        let ctx = Context::create();
        for family in [7u8, 9, 200, u8::MAX] {
            assert!(
                BitIntrinsicRow::of(&ctx, family, 64).is_none(),
                "family {family} is not one this table names — it must refuse, not default"
            );
        }
    }
}
