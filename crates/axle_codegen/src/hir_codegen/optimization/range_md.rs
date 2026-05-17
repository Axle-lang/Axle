//! `!range` metadata on integer / bool / enum-tag loads.
//!
//! Audit item 3.1.3. The metadata tells LLVM the loaded integer
//! takes values in `[lo, hi)` — strictly half-open. With that
//! information LLVM can:
//!
//!   * eliminate redundant zero/sign extensions
//!   * fold downstream comparisons (`v < hi` → `true`)
//!   * pick `jmp_table` over chained `cmp+je` for `match`/`switch`
//!
//! P2.4 wires the boolean case (`Bool` stored as `i8` carries
//! `!range !{i8 0, i8 2}`); the enum-tag extension (`attach_tag_range`)
//! lands on the RTTI tag load in `expr/rtti.rs` so descendants of
//! the loaded `i32` are constrained to `[0, n_types)`. Bounds-driven
//! integer ranges (audit 3.1.13) ride on the same `attach_int_range`
//! builder once `bounds::infer` data reaches load sites.

use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

/// Canonical metadata kind name LLVM looks up for the range stream.
const KIND_RANGE: &str = "range";

/// Build the `!{ i<N> lo, i<N> hi }` range node and stamp it on
/// `inst`. Both `lo` and `hi` must fit in the integer width used
/// by the load — passing values that don't is a programming error
/// (LLVM may silently mis-attach).
pub(crate) fn attach_int_range<'ctx>(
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

/// Convenience: when a value loaded from memory is known to be a
/// bool stored as `i8`, attach `!range !{i8 0, i8 2}` to its
/// underlying load instruction. No-op when `value` isn't an i8
/// load (constant, narrowed already, etc.).
pub(crate) fn attach_bool_storage_range<'ctx>(context: &'ctx Context, value: BasicValueEnum<'ctx>) {
    let BasicValueEnum::IntValue(iv) = value else {
        return;
    };
    if iv.get_type().get_bit_width() != 8 {
        return;
    }
    let Some(inst) = iv.as_instruction() else {
        return;
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    attach_int_range(context, inst, 8, 0, 2);
}

/// Convenience: when a value loaded from memory is known to be a
/// `Char` (HIR `Char`, lowered to `i32`), attach
/// `!range !{i32 0, i32 0x110000}` so LLVM knows the loaded value is
/// a valid Unicode scalar magnitude. The surrogate-pair gap
/// (`U+D800..U+DFFF`) can't be expressed in a single contiguous
/// range — the bound is the tightest one-range superset.
///
/// No-op when `value` isn't an i32 load (constant char literal,
/// already-narrowed value, etc.).
pub(crate) fn attach_char_range<'ctx>(context: &'ctx Context, value: BasicValueEnum<'ctx>) {
    let BasicValueEnum::IntValue(iv) = value else {
        return;
    };
    if iv.get_type().get_bit_width() != 32 {
        return;
    }
    let Some(inst) = iv.as_instruction() else {
        return;
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    attach_int_range(context, inst, 32, 0, 0x0011_0000);
}

/// Stamp `!range !{ iN 0, iN n_variants }` onto the load that
/// produced `value`. Used on enum-tag and RTTI-tag loads where
/// the language guarantees the tag stays inside `[0, n_variants)`.
/// No-op when `value` is not the result of a Load instruction
/// (constants, already-narrowed values, …) or when
/// `n_variants == 0` (vacuous range — LLVM treats it as
/// "unreachable" which we don't want to claim from codegen).
pub(crate) fn attach_tag_range<'ctx>(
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
