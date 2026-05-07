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
//! Today P2.4 wires only the boolean case: a `Bool` HIR value is
//! stored in arrays / fields as `i8`, but the language guarantees
//! it carries 0 or 1 only. Loads of that storage now carry
//! `!range !{i8 0, i8 2}`. Enum-tag and bounds-driven integer
//! ranges (audit 3.1.13) ride on the same builder once the
//! relevant inputs (enum variant counts, `bounds::infer` ranges)
//! reach this site — left as a follow-up wiring.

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
    let int_ty = context.custom_width_int_type(bit_width);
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
pub(crate) fn attach_bool_storage_range<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
) {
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
