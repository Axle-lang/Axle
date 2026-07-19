//! `!range` metadata on integer / bool / enum-tag loads.
//!
//! The metadata tells LLVM the loaded integer takes values in
//! `[lo, hi)` — strictly half-open. With that information LLVM can:
//!
//!   * eliminate redundant zero/sign extensions
//!   * fold downstream comparisons (`v < hi` → `true`)
//!   * pick `jmp_table` over chained `cmp+je` for `match`/`switch`
//!
//! The bool case (`Bool` stored as `i8` carries
//! `!range !{i8 0, i8 2}`) and the enum-tag extension
//! (`attach_tag_range`) on the RTTI tag load in `expr/rtti.rs`
//! constrain descendants of the loaded `i32` to `[0, n_types)`.
//! Bounds-driven integer ranges ride on the same `attach_int_range`
//! builder once `bounds::infer` data reaches load sites.

use crate::error::CodegenError;
use axle_codegen_kernel::{kind_id, md_node, set_metadata};
use axle_common::abi::llvm_md;
use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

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
/// `inst`. Both `lo` and `hi_exclusive` must fit in the integer width
/// used by the load; an endpoint that doesn't is dropped to a no-op
/// (see the width guard below) rather than silently truncated by
/// `const_int` into a degenerate / poison range.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach_int_range<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
    bit_width: u32,
    lo: u64,
    hi_exclusive: u64,
) -> Result<(), CodegenError> {
    // inkwell 0.9 took `bit_width: NonZeroU32` and returns
    // `Result<IntType, &str>`. The width is sema-pinned at the call
    // site (only `i1`/`i8`/`i16`/`i32`/`i64` reach here), so the
    // unwrap path is unreachable in practice; surface as a no-op
    // attach-failure rather than a panic.
    let Some(nz_bits) = std::num::NonZeroU32::new(bit_width) else {
        return Ok(());
    };
    // Defensive: `const_int` silently truncates an out-of-width value,
    // which can fold a `!range` into an empty/poison interval that LLVM
    // reads as "unreachable" — a miscompile. The same guard
    // `attach_tag_range` applies to its exclusive endpoint: for a
    // sub-64-bit width, both endpoints must fit in `2^bit_width`.
    // 64-bit (and wider) can express any `u64`, so it is exempt.
    if bit_width < 64 {
        let representable = 1u64 << bit_width;
        if lo >= representable || hi_exclusive > representable {
            return Ok(());
        }
    }
    let Ok(int_ty) = context.custom_width_int_type(nz_bits) else {
        return Ok(());
    };
    let lo_md = int_ty.const_int(lo, false);
    let hi_md = int_ty.const_int(hi_exclusive, false);
    let node = md_node(context, &[lo_md.into(), hi_md.into()]);
    set_metadata(inst, kind_id(context, llvm_md::KIND_RANGE), node)?;
    Ok(())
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
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach_for_hir_load<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    hir_ty: &HirType,
) -> Result<(), CodegenError> {
    match hir_ty {
        HirType::Bool => attach_fixed_range(
            context,
            value,
            BOOL_STORAGE_WIDTH,
            0,
            BOOL_RANGE_HI_EXCLUSIVE,
        ),
        HirType::Char => attach_fixed_range(
            context,
            value,
            CHAR_STORAGE_WIDTH,
            0,
            CHAR_RANGE_HI_EXCLUSIVE,
        ),
        _ => Ok(()),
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
) -> Result<(), CodegenError> {
    let BasicValueEnum::IntValue(iv) = value else {
        return Ok(());
    };
    if iv.get_type().get_bit_width() != expected_bits {
        return Ok(());
    }
    let Some(inst) = iv.as_instruction() else {
        return Ok(());
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return Ok(());
    }
    attach_int_range(context, inst, expected_bits, lo, hi_exclusive)
}

/// Stamp `!range !{ iN 0, iN n_variants }` onto the load that
/// produced `value`. Used on enum-tag and RTTI-tag loads where
/// the language guarantees the tag stays inside `[0, n_variants)`.
/// No-op when `value` is not the result of a Load instruction
/// (constants, already-narrowed values, …) or when
/// `n_variants == 0` (vacuous range — LLVM treats it as
/// "unreachable" which we don't want to claim from codegen).
///
/// The exclusive upper bound `n_variants` must itself be
/// representable in the load's integer width: when `n_variants`
/// equals the count of representable values (e.g. an `i8` tag with
/// 256 variants), the endpoint `256` wraps to `0` in the `i8`
/// constant, yielding the degenerate range `!{i8 0, i8 0}`. LLVM
/// reads that empty range as "value is poison", folding the
/// downstream `match` to `unreachable` — a silent miscompile. The
/// range is therefore skipped entirely when the endpoint is not
/// representable; the type already constrains the tag and the
/// missing hint only forgoes a redundant-check elimination.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach_tag_range<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    n_variants: u64,
) -> Result<(), CodegenError> {
    if n_variants == 0 {
        return Ok(());
    }
    let BasicValueEnum::IntValue(iv) = value else {
        return Ok(());
    };
    let bit_width = iv.get_type().get_bit_width();
    let Some(inst) = iv.as_instruction() else {
        return Ok(());
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return Ok(());
    }
    // Number of values representable in `bit_width` (`2^bit_width`).
    // The exclusive endpoint `n_variants` must be < this count to be
    // expressible as an `iN` constant; at or above it the endpoint
    // wraps and the range degenerates (see the doc comment). A width
    // of 64+ can express any `u64` endpoint, so the guard only bites
    // on the narrow tags codegen actually emits (i8/i16/i32).
    if bit_width < 64 {
        let representable = 1u64 << bit_width;
        if n_variants >= representable {
            return Ok(());
        }
    }
    attach_int_range(context, inst, bit_width, 0, n_variants)
}

#[cfg(test)]
mod tag_range_tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::AddressSpace;

    /// Load an `iN` value from a pointer parameter and return the
    /// loaded `BasicValueEnum` plus the IR text, so tests can assert
    /// what range metadata (if any) was stamped.
    fn load_int_and_ir(context: &Context, bit_width: u32, n_variants: u64) -> String {
        let module = context.create_module("tag_range_test");
        let builder = context.create_builder();
        let int_ty = context
            .custom_width_int_type(std::num::NonZeroU32::new(bit_width).expect("non-zero width"))
            .expect("valid integer width");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = int_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_tag", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let ptr = f.get_nth_param(0).expect("param 0").into_pointer_value();
        let loaded = builder
            .build_load(int_ty, ptr, "tag")
            .expect("build_load must succeed");
        attach_tag_range(context, loaded, n_variants).expect("attach tag range");
        builder
            .build_return(Some(&loaded))
            .expect("build_return must succeed");
        module.print_to_string().to_string()
    }

    /// `n_variants == 2^bit_width` (i8 tag, 256 variants): the
    /// exclusive endpoint `256` is not representable in `i8`, so no
    /// `!range` is attached. Stamping `!{i8 0, i8 0}` here would mark
    /// the loaded tag poison and fold the match to `unreachable`.
    #[test]
    fn tag_range_skipped_when_endpoint_not_representable_i8_256() {
        let context = Context::create();
        let ir = load_int_and_ir(&context, 8, 256);
        assert!(
            !ir.contains("!range"),
            "no !range when the exclusive endpoint is unrepresentable; got:\n{}",
            ir
        );
    }

    /// A representable endpoint (i8 tag, 200 variants) still gets the
    /// `!range` hint — the guard must not over-suppress.
    #[test]
    fn tag_range_attached_when_endpoint_representable_i8_200() {
        let context = Context::create();
        let ir = load_int_and_ir(&context, 8, 200);
        assert!(
            ir.contains("!range"),
            "!range must attach for a representable endpoint; got:\n{}",
            ir
        );
    }

    /// Load an `iN` value, run `attach_for_hir_load` with `hir_ty`, and
    /// return the module IR so tests can assert what `!range` landed.
    fn load_for_hir_ty_ir(context: &Context, bit_width: u32, hir_ty: &HirType) -> String {
        let module = context.create_module("hir_load_range_test");
        let builder = context.create_builder();
        let int_ty = context
            .custom_width_int_type(std::num::NonZeroU32::new(bit_width).expect("non-zero width"))
            .expect("valid integer width");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = int_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_typed", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let ptr = f.get_nth_param(0).expect("param 0").into_pointer_value();
        let loaded = builder
            .build_load(int_ty, ptr, "v")
            .expect("build_load must succeed");
        attach_for_hir_load(context, loaded, hir_ty).expect("attach hir range");
        builder
            .build_return(Some(&loaded))
            .expect("build_return must succeed");
        module.print_to_string().to_string()
    }

    /// A `Bool` load (`i8`) is stamped with the `[0, 2)` range node.
    /// LLVM prints the operand tuple as a referenced node, so assert on
    /// the `!range` presence and the `{i8 0, i8 2}` operand text
    /// separately.
    #[test]
    fn test_attach_for_hir_load_bool_stamps_i8_range() {
        let context = Context::create();
        let ir = load_for_hir_ty_ir(&context, BOOL_STORAGE_WIDTH, &HirType::Bool);
        assert!(
            ir.contains("!range"),
            "Bool load must carry !range; got:\n{ir}"
        );
        assert!(
            ir.contains("i8 0, i8 2"),
            "Bool range node must be [0, 2) on i8; got:\n{ir}"
        );
    }

    /// A `Char` load (`i32`) is stamped `[0, 0x110000)`.
    #[test]
    fn test_attach_for_hir_load_char_stamps_i32_range() {
        let context = Context::create();
        let ir = load_for_hir_ty_ir(&context, CHAR_STORAGE_WIDTH, &HirType::Char);
        assert!(
            ir.contains("!range"),
            "Char load must carry !range; got:\n{ir}"
        );
        assert!(
            ir.contains("i32 0, i32 1114112"),
            "Char range node must be [0, 0x110000) on i32; got:\n{ir}"
        );
    }

    /// The width guard bites: a `Bool` HIR type asked of an `i32` load
    /// does not match the `i8` storage width, so no `!range` attaches.
    #[test]
    fn test_attach_for_hir_load_wrong_width_is_noop() {
        let context = Context::create();
        // i32 load with HirType::Bool (expects i8) → width mismatch.
        let ir = load_for_hir_ty_ir(&context, 32, &HirType::Bool);
        assert!(
            !ir.contains("!range"),
            "a width mismatch must skip the range; got:\n{ir}"
        );
    }

    /// `attach_int_range` no-ops when the bit width is zero (the
    /// `NonZeroU32` guard) — the load stays unannotated.
    #[test]
    fn test_attach_int_range_zero_width_is_noop() {
        let context = Context::create();
        let module = context.create_module("int_range_zero_test");
        let builder = context.create_builder();
        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = i32_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_v", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let ptr = f.get_nth_param(0).expect("param 0").into_pointer_value();
        let loaded = builder.build_load(i32_ty, ptr, "v").expect("load");
        let inst = loaded
            .into_int_value()
            .as_instruction()
            .expect("load lowers to an instruction");
        attach_int_range(&context, inst, 0, 0, 4).expect("no-op attach");
        builder.build_return(Some(&loaded)).expect("ret");
        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("!range"),
            "zero-width range must be a no-op; got:\n{ir}"
        );
    }
}
