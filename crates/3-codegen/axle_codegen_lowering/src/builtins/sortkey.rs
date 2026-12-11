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
//! | `i8`..`i64`             | sign-extend to `i64`, flip bit 63 (signed→unsigned order) |
//! | `u8`..`u64` / `bool` / `char` | zero-extend to `i64` (already unsigned)    |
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
//! operand it aborts, then yields a `0` no execution reads.
//!
//! **Why an abort and not a neutral key.** Both compile. A neutral key would
//! rest its harmlessness entirely on `ArrayList<T>.sort()`'s `match type T`
//! never sending a non-radix `T` down the radix path: should one arrive, every
//! element keys to `0`, each LSD pass becomes a no-op, and the call answers
//! with an unsorted list and no error. The abort turns that routing regression
//! into a diagnostic on the first element, at no cost to a program whose
//! routing is right — the call is never reached there.

use axle_common::{abi, IntBits};
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::compare::{FloatCmp, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Value};
use axle_codegen_llvm_kernel::widths::SignFill;

use crate::error::{msg, CodegenError};
use crate::labels;
use crate::runtime_call::RuntimeCall;
use crate::ProgramCodegen;

/// Position of the sign bit in an `i64` key.
const I64_SIGN_POSITION: u64 = 63;

/// Position of the sign bit in an `f64`'s bit pattern.
const F64_SIGN_POSITION: u64 = 63;

/// Position of the sign bit in an `f32`'s bit pattern.
const F32_SIGN_POSITION: u64 = 31;

/// An `f32` NaN's key: the largest an `f32` key (the low 32 bits) can be.
const F32_NAN_KEY: u64 = u32::MAX as u64;

/// Lower `sortKey(x) : i64` to an order-preserving unsigned key.
///
/// # Errors
/// Returns a typed [`CodegenError`] on a non-radix-eligible operand type
/// or an IR-assembly failure.
pub(super) fn lower_sort_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Same peel as `compare` / `hash_key`: the ABI is the bare value's.
    let arg_ty = args[0].ty.peel_ownership();
    let v = cg.lower_expr(&args[0])?;
    match arg_ty {
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64 => int_key(cg, v, arg_ty.scalar_signedness()),
        // Neither is an integer by `int_kind`, so each names its own
        // witness: both are non-negative by construction.
        HirType::Bool | HirType::Char => int_key(cg, v, ScalarSignedness::Unsigned),
        HirType::F64 => float64_key(cg, v),
        HirType::F32 => float32_key(cg, v),
        // No radix order: the abort documents a routing regression. Variants
        // are named so a new `HirType` must pick a side.
        HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        // `peel_ownership` already took the window off, so a bounded slot type
        // cannot arrive here.
        | HirType::Bounded { .. }
        | HirType::Error => non_radix_key(cg),
    }
}

/// The key of an operand with no radix order: an abort naming the routing
/// that should have kept it away, then a `0` no execution reads.
///
/// `axle_panic_msg` is not `noreturn` to LLVM, so the block stays open and the
/// IR the call site emits after the key still has somewhere to go.
fn non_radix_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<Value<'ctx>, CodegenError> {
    let msg_ptr = cg.panic_message_ptr(abi::SORT_KEY_NON_RADIX_MSG)?;
    RuntimeCall::new(cg, abi::symbol::PANIC_MSG)
        .arg(msg_ptr.as_c_arg())
        .build(labels::LL_SORT_KEY_NON_RADIX_ABORT)?;
    Ok(cg.ir().const_i64(0).into())
}

/// Integer → the order-preserving `i64` key radix sort compares unsigned.
///
/// Two steps off one witness: widen the way `signedness` says, then map the
/// ordering onto unsigned. A signed value gets its sign bit flipped, moving
/// `i64::MIN..-1` below `0..i64::MAX`; an unsigned one is already ordered by
/// its bits, and flipping would sort the top half of `u64` below the bottom.
fn int_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let a = downcast::expect_int(v, msg::SORTKEY_INTEGER_OPERAND_LOWERS_TO_AN_INT)?;
    let wide = cg.match_int_width(a, i64_ty, signedness)?;
    if !signedness.is_signed() {
        return Ok(wide.into());
    }
    let sign_bit = cg.ir().const_u64(1u64 << I64_SIGN_POSITION);
    Ok(cg
        .ir()
        .xor(wide, sign_bit, labels::LL_SORT_KEY_SIGN_FLIPPED)?
        .into())
}

/// `f64` → order-preserving `i64` key, NaN last.
fn float64_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let f = downcast::expect_float(v, msg::SORTKEY_FLOAT_OPERAND_LOWERS_TO_A_FLOAT)?;
    let bits = cg.ir().bit_cast(f, i64_ty, labels::LL_SORT_KEY_BITS)?;
    let transformed = order_preserving(cg, bits, F64_SIGN_POSITION)?;
    // Every NaN takes the maximum key, matching `compare`'s NaN-last order.
    let is_nan = cg
        .ir()
        .float_compare(FloatCmp::IsNan, f, f, labels::LL_SORT_KEY_IS_NAN)?;
    let all_ones = i64_ty.const_all_ones();
    let key = cg
        .ir()
        .select(is_nan, all_ones, transformed, labels::LL_SORT_KEY_RESULT)?;
    Ok(key.into())
}

/// `f32` → order-preserving 32-bit key zero-extended into `i64`, NaN last.
fn float32_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i32_ty = cg.types().int(IntBits::B32);
    let i64_ty = cg.types().int(IntBits::B64);
    let f = downcast::expect_float(v, msg::SORTKEY_FLOAT_OPERAND_LOWERS_TO_A_FLOAT)?;
    let bits = cg.ir().bit_cast(f, i32_ty, labels::LL_SORT_KEY_BITS)?;
    let transformed = order_preserving(cg, bits, F32_SIGN_POSITION)?;
    let wide = cg
        .ir()
        .int_z_extend(transformed, i64_ty, labels::LL_SORT_KEY_WIDE)?;
    let is_nan = cg
        .ir()
        .float_compare(FloatCmp::IsNan, f, f, labels::LL_SORT_KEY_IS_NAN)?;
    let nan_key = cg.ir().const_u64(F32_NAN_KEY);
    let key = cg
        .ir()
        .select(is_nan, nan_key, wide, labels::LL_SORT_KEY_RESULT)?;
    Ok(key.into())
}

/// The order-preserving float bit transform on an `N`-bit pattern
/// (`sign_pos = N - 1`): negatives flip all bits, positives only the sign bit.
/// `key = bits ^ ((bits >>a sign_pos) | signbit)`.
fn order_preserving<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bits: Int<'ctx>,
    sign_pos: u64,
) -> Result<Int<'ctx>, CodegenError> {
    let ty = bits.repr();
    let shift = cg.ir().const_bits(ty, sign_pos, SignFill::Zeroed);
    // Arithmetic shift: all-ones for a negative, zero otherwise.
    let spread = cg.ir().right_shift(
        bits,
        shift,
        Signedness::Signed,
        labels::LL_SORT_KEY_SIGN_SPREAD,
    )?;
    let sign_bit = cg.ir().const_bits(ty, 1u64 << sign_pos, SignFill::Zeroed);
    let mask = cg.ir().or(spread, sign_bit, labels::LL_SORT_KEY_MASK)?;
    Ok(cg.ir().xor(bits, mask, labels::LL_SORT_KEY_ORDERED)?)
}

#[cfg(test)]
#[path = "sortkey_tests.rs"]
mod tests;
