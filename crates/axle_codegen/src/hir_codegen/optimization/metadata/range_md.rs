//! `!range` metadata on integer / bool / enum-tag loads.
//!
//! The metadata tells LLVM the loaded integer takes values in
//! `[lo, hi)` — strictly half-open. With that information LLVM can:
//!
//!   * eliminate redundant zero/sign extensions
//!   * fold downstream comparisons (`v < hi` → `true`)
//!   * pick `jmp_table` over chained `cmp+je` for `match`/`switch`
//!
//! The boolean case (`Bool` stored as `i8` carries
//! `!range !{i8 0, i8 2}`) and the enum-tag extension
//! (`attach_tag_range`) on the RTTI tag load in `expr/rtti.rs`
//! constrain descendants of the loaded `i32` to `[0, n_types)`.
//! Bounds-driven integer ranges ride on the same `attach_int_range`
//! builder once `bounds::infer` data reaches load sites.

use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

/// Canonical metadata kind name LLVM looks up for the range stream.
const KIND_RANGE: &str = "range";

/// Storage width of `Bool` in memory (Axle stores bool as `i8`).
const BOOL_STORAGE_WIDTH: u32 = 8;
/// Storage width of `Char` (Axle's `Char` is a Unicode scalar, lowered to `i32`).
const CHAR_STORAGE_WIDTH: u32 = 32;
/// Exclusive upper bound for `Bool` payload (`0` or `1`).
const BOOL_RANGE_HI_EXCLUSIVE: u64 = 2;
/// Exclusive upper bound for a Unicode scalar value. The surrogate
/// gap `[U+D800..U+E000)` cannot be expressed as a single contiguous
/// range — this is the tightest one-range superset the language
/// semantics allow.
const CHAR_RANGE_HI_EXCLUSIVE: u64 = 0x0011_0000;

/// Build the `!{ i<N> lo, i<N> hi }` range node and stamp it on
/// `inst`. Both `lo` and `hi` must fit in the integer width used
/// by the load — passing values that don't is a programming error
/// (LLVM may silently mis-attach).
pub(in crate::hir_codegen) fn attach_int_range<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
    bit_width: u32,
    lo: u64,
    hi_exclusive: u64,
) {
    // inkwell 0.9 took `bit_width: NonZeroU32` and returns
    // `Result<IntType, &str>`. The width is sema-pinned at the call
    // site (only `i1`/`i8`/`i16`/`i32`/`i64` reach here), so the
    // unwrap path is unreachable in practice; surface as a no-op
    // attach-failure rather than a panic.
    let Some(nz_bits) = std::num::NonZeroU32::new(bit_width) else {
        return;
    };
    let Ok(int_ty) = context.custom_width_int_type(nz_bits) else {
        return;
    };
    let lo_md = int_ty.const_int(lo, false);
    let hi_md = int_ty.const_int(hi_exclusive, false);
    let node = context.metadata_node(&[lo_md.into(), hi_md.into()]);
    let kind = context.get_kind_id(KIND_RANGE);
    inst.set_metadata(node, kind).ok();
}

/// Attach the `!range` metadata implied by `hir_ty` to the load that
/// produced `value`. Single dispatch point for all language-fixed
/// integer ranges, so call sites just hand over the HIR type and the
/// loaded value — no per-type branching at the use site.
///
/// Currently dispatches on `Bool` (i8 `[0, 2)`) and `Char`
/// (i32 `[0, 0x110000)`). Other HIR types are a no-op. The bounds
/// for each variant are pinned in module-level constants
/// (`BOOL_RANGE_HI_EXCLUSIVE`, `CHAR_RANGE_HI_EXCLUSIVE`) — change
/// the language semantics once, here.
///
/// No-op when `value` isn't a Load instruction at the expected
/// storage width (constants, already-narrowed values, etc.).
pub(in crate::hir_codegen) fn attach_for_hir_load<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    hir_ty: &HirType,
) {
    match hir_ty {
        HirType::Bool => {
            attach_fixed_range(
                context,
                value,
                BOOL_STORAGE_WIDTH,
                0,
                BOOL_RANGE_HI_EXCLUSIVE,
            );
        }
        HirType::Char => {
            attach_fixed_range(
                context,
                value,
                CHAR_STORAGE_WIDTH,
                0,
                CHAR_RANGE_HI_EXCLUSIVE,
            );
        }
        _ => {}
    }
}

/// Stamp `!range !{ iN lo, iN hi }` on the underlying Load
/// instruction of `value`, only when the load's bit width matches
/// `expected_bits`. Guard against constants, narrowed values, and
/// non-load instructions where the metadata would be either
/// meaningless or misattached.
fn attach_fixed_range<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    expected_bits: u32,
    lo: u64,
    hi_exclusive: u64,
) {
    let BasicValueEnum::IntValue(iv) = value else {
        return;
    };
    if iv.get_type().get_bit_width() != expected_bits {
        return;
    }
    let Some(inst) = iv.as_instruction() else {
        return;
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    attach_int_range(context, inst, expected_bits, lo, hi_exclusive);
}

/// Stamp `!range !{ iN 0, iN n_variants }` onto the load that
/// produced `value`. Used on enum-tag and RTTI-tag loads where
/// the language guarantees the tag stays inside `[0, n_variants)`.
/// No-op when `value` is not the result of a Load instruction
/// (constants, already-narrowed values, …) or when
/// `n_variants == 0` (vacuous range — LLVM treats it as
/// "unreachable" which we don't want to claim from codegen).
pub(in crate::hir_codegen) fn attach_tag_range<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    n_variants: u64,
) {
    if n_variants == 0 {
        return;
    }
    let BasicValueEnum::IntValue(iv) = value else {
        return;
    };
    let bit_width = iv.get_type().get_bit_width();
    let Some(inst) = iv.as_instruction() else {
        return;
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    // Cap `n_variants` to the largest value representable in
    // `bit_width` to stay inside LLVM's range-metadata contract.
    let cap = if bit_width >= 64 {
        u64::MAX
    } else {
        1u64 << bit_width
    };
    let hi = n_variants.min(cap);
    attach_int_range(context, inst, bit_width, 0, hi);
}
