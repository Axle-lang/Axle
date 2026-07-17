//! `sortKey(x) : i64` — an order-preserving radix key, static-dispatched
//! from the operand's compile-time type.
//!
//! Sibling of `compare` (`cmp3.rs`): where `compare` yields a three-way
//! ordering, `sortKey` yields an unsigned `i64` whose **plain unsigned
//! byte order reproduces the type's total order** — exactly `compare`'s
//! order. This is the single primitive the pure-Axle LSD radix `sort()`
//! fast path keys on: one generic radix body extracts bytes from
//! `sortKey(element)` for every radix-eligible `T`.
//!
//! Dispatched here at codegen rather than in sema for the same reason as
//! `compare` / `hash_key`: the generic sort body is type-checked once
//! against `TypeParam(0)` then substituted, so the key transform resolves
//! to the right backend at lowering time from `args[0].ty` (concrete
//! after sema's instantiation pass).
//!
//! | operand type            | key                                              |
//! |-------------------------|--------------------------------------------------|
//! | `i8` / `i16`/`i32`/`i64`| sign-extend to `i64`, flip bit 63 (signed→unsigned order) |
//! | `bool` / `char`         | zero-extend to `i64` (already unsigned)          |
//! | `f32` / `f64`           | NaN-last order-preserving bit transform          |
//!
//! **Signed integers.** Flipping the sign bit maps `[i64::MIN, i64::MAX]`
//! monotonically onto `[0, u64::MAX]`, so the unsigned byte order matches
//! the signed value order. Narrower ints sign-extend first, preserving
//! their signed order in the wider space.
//!
//! **Floats.** The standard order-preserving transform: negative floats
//! flip all bits (reversing their bit order so more-negative sorts
//! lower), positive floats flip only the sign bit (so they sort above
//! every negative). Any `NaN` is forced to the maximum key so it sorts
//! **after** every non-NaN value — matching `compare`'s NaN-last total
//! order (a negative-signed NaN's natural transform would otherwise sort
//! first). `f32` keys occupy the low 32 bits; a NaN maps to `0xFFFF_FFFF`
//! so it stays the largest among them.
//!
//! A `string` / `User(_)` / non-scalar operand has no radix key. It is
//! never *sorted* by radix — `ArrayList<T>.sort()` routes those to the
//! comparison introsort via a `match type T` — but the radix method is
//! still monomorphised for every `T` (a synthesised stdlib class emits one
//! function per method regardless of which arm calls it), so `sortKey`
//! must be **total** to keep that dead code compilable. For a non-radix
//! operand it returns a neutral `0` key: unreachable at run time (the
//! radix body it lives in is never called for such a `T`), so its value is
//! immaterial — it only has to type-check.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_codegen_kernel::{expect_float, expect_int};
use axle_hir::{HirExpr, HirType};
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::FloatPredicate;

/// Lower `sortKey(x) : i64` to an order-preserving unsigned key.
///
/// # Errors
/// Returns a typed [`CodegenError`] on a non-radix-eligible operand type
/// or an inkwell IR failure.
pub(super) fn lower_sort_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (one operand) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(1)` check before this lowering runs. `peel_hash_key`
    // is the shared ownership-peel predicate (identical ABI to the bare
    // value), the same peel `compare` / `hash_key` apply.
    let arg_ty = args[0].ty.peel_hash_key().clone();
    let v = cg.lower_expr(&args[0])?;
    match arg_ty {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 => signed_int_key(cg, v),
        HirType::Bool | HirType::Char => unsigned_int_key(cg, v),
        HirType::F64 => float64_key(cg, v),
        HirType::F32 => float32_key(cg, v),
        // Non-radix operand: dead code (the radix body is never called for
        // this `T`). A neutral `0` keeps it compilable; the value is never
        // observed. See the module doc.
        _ => Ok(cg.ir().const_i64(0).into()),
    }
}

/// Signed integer → sign-extend to `i64`, then flip bit 63.
fn signed_int_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let a = expect_int(v, "sortKey integer operand lowers to an int")?;
    let wide = cg
        .ir()
        .int_s_extend_or_bit_cast(a, i64_ty, labels::LL_NOOP)?;
    let sign_bit = cg.ir().const_u64(1u64 << 63);
    Ok(cg.ir().xor(wide, sign_bit, labels::LL_NOOP)?.into())
}

/// `bool` / `char` — already unsigned; zero-extend to `i64`.
fn unsigned_int_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let a = expect_int(v, "sortKey bool/char operand lowers to an int")?;
    Ok(cg
        .ir()
        .int_z_extend_or_bit_cast(a, i64_ty, labels::LL_NOOP)?
        .into())
}

/// `f64` → order-preserving `i64` key, NaN last.
fn float64_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let f = expect_float(v, "sortKey float operand lowers to a float")?;
    let bits = cg.ir().bit_cast(f, i64_ty, labels::LL_NOOP)?;
    let bits = expect_int(bits, "bitcast f64 yields i64")?;
    let transformed = order_preserving(cg, bits, 63)?;
    // Any NaN → maximum key, so every NaN sorts after every non-NaN
    // (matching `compare`'s NaN-last order). `fcmp uno x, x` is true iff x
    // is NaN.
    let is_nan = cg
        .ir()
        .float_compare(FloatPredicate::UNO, f, f, labels::LL_NOOP)?;
    let all_ones = cg.ir().const_all_ones(i64_ty);
    let key = cg
        .ir()
        .select(is_nan, all_ones, transformed, labels::LL_NOOP)?;
    Ok(key)
}

/// `f32` → order-preserving 32-bit key zero-extended into `i64`, NaN last.
fn float32_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let i64_ty = cg.context.i64_type();
    let f = expect_float(v, "sortKey float operand lowers to a float")?;
    let bits = cg.ir().bit_cast(f, i32_ty, labels::LL_NOOP)?;
    let bits = expect_int(bits, "bitcast f32 yields i32")?;
    let transformed = order_preserving(cg, bits, 31)?;
    let wide = cg.ir().int_z_extend(transformed, i64_ty, labels::LL_NOOP)?;
    let is_nan = cg
        .ir()
        .float_compare(FloatPredicate::UNO, f, f, labels::LL_NOOP)?;
    // f32 keys live in the low 32 bits, so a NaN maps to `0xFFFF_FFFF` to
    // stay the largest among them.
    let nan_key = cg.ir().const_u64(0xFFFF_FFFF);
    let key = cg.ir().select(is_nan, nan_key, wide, labels::LL_NOOP)?;
    Ok(key)
}

/// The order-preserving float bit transform on an `N`-bit integer bit
/// pattern (`sign_pos = N - 1`): negatives flip all bits, positives flip
/// only the sign bit. `mask = (bits >>a sign_pos) | signbit`, key = bits ^ mask.
fn order_preserving<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bits: IntValue<'ctx>,
    sign_pos: u64,
) -> Result<IntValue<'ctx>, CodegenError> {
    let ty = bits.get_type();
    let shift = cg.ir().const_int_of(ty, sign_pos, false);
    // Arithmetic shift: all-ones when the sign bit is set (negative), all
    // zeros otherwise.
    let spread = cg.ir().right_shift(bits, shift, true, labels::LL_NOOP)?;
    let sign_bit = cg.ir().const_int_of(ty, 1u64 << sign_pos, false);
    let mask = cg.ir().or(spread, sign_bit, labels::LL_NOOP)?;
    Ok(cg.ir().xor(bits, mask, labels::LL_NOOP)?)
}
