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
//!
//! # Why only representation-invariant ranges live here
//!
//! Every range stamped through this module is a property of how the
//! language *stores* a value: a `Bool` byte holds `0` or `1`, a `Char`
//! word holds a Unicode scalar, an RTTI tag indexes the type table.
//! Such a bound holds on every execution of the load, which is what
//! `!range` asserts — LLVM is free to move a speculatable load, and the
//! metadata travels with it.
//!
//! The intervals `axle_sema`'s range analysis proves
//! ([`axle_hir::ProvenRange`], reachable at a call argument and a
//! `Div`/`Mod` operand) are a different kind of fact: they are the
//! converged state of a *forward, flow-sensitive* abstract
//! interpretation, so they describe the value at one program point, on
//! the paths that reach it. Hoisting a load above the branch that
//! established such a bound turns a true interval into a false one, and
//! a false `!range` yields poison that folds every dependent path to
//! `unreachable`. Those proofs are therefore announced at the site that
//! owns them — `@llvm.assume` in `expr::args`, which is
//! control-dependent by construction — and never stamped here.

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
/// `inst`.
///
/// The single owner of `!range` well-formedness: a pair this function
/// cannot express as a non-empty forward interval in `bit_width` bits is
/// dropped to a no-op rather than transcribed. Callers therefore hand
/// over the bound they proved and need no guard of their own.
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
    // `const_int` silently truncates an out-of-width value, and a
    // truncated endpoint states an interval nobody proved. For a
    // sub-64-bit width both endpoints must be *strictly* below
    // `2^bit_width`.
    //
    // The exclusive endpoint at exactly `2^bit_width` is the full-range
    // case and is the reason the bound is strict. It truncates to `0`,
    // and `!{iN lo, iN 0}` is read by LLVM as the wrapping interval
    // `[lo, MAX] ∪ [MIN, 0)` — correct for `lo > 0`, but for `lo == 0`
    // it degenerates to `!{iN 0, iN 0}`, the one form LangRef forbids
    // outright (it requires the two endpoints to differ) and the
    // verifier rejects. A full range constrains nothing, so refusing
    // the whole case costs no information and removes the endpoint
    // arithmetic that separates the sound half from the invalid one.
    //
    // 64-bit (and wider) can express any `u64` endpoint, so the width
    // test does not apply there.
    if bit_width < 64 {
        let representable = 1u64 << bit_width;
        if lo >= representable || hi_exclusive >= representable {
            return Ok(());
        }
    }
    // `[lo, hi)` must name a non-empty forward interval. `lo == hi` is
    // the empty set: LLVM reads the loaded value as poison and folds
    // every path that depends on it to `unreachable` — a miscompile
    // from a claim that was only meant to be a hint. `lo > hi` is
    // LLVM's wrapping form, well-formed but not what any caller here
    // means to state, so an accidentally inverted pair is dropped
    // rather than emitted as a range nobody proved.
    if lo >= hi_exclusive {
        return Ok(());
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
/// (constants, already-narrowed values, …).
///
/// A tag count this width cannot express — an `i8` tag with 256
/// variants, or the vacuous `n_variants == 0` — is dropped by
/// [`attach_int_range`], which owns that judgement for every caller.
/// The type already constrains the tag, so the missing hint only
/// forgoes a redundant-check elimination.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach_tag_range<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    n_variants: u64,
) -> Result<(), CodegenError> {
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
    /// `!range` hint — the guard must not over-suppress — and the node
    /// carries the endpoints asked for, not merely *some* range.
    #[test]
    fn tag_range_attached_when_endpoint_representable_i8_200() {
        let context = Context::create();
        let ir = load_int_and_ir(&context, 8, 200);
        assert!(
            ir.contains("!range"),
            "!range must attach for a representable endpoint; got:\n{}",
            ir
        );
        // 200 does not fit an `i8` signed, and LLVM's constant printer
        // has a free choice of spelling for the endpoint; accept either
        // so the assertion pins the *value*, not the formatter.
        assert!(
            ir.contains("i8 0, i8 -56") || ir.contains("i8 0, i8 200"),
            "the tag range node must be [0, 200) on i8; got:\n{ir}"
        );
    }

    /// A tag with no variants names the empty set. Stamping `[0, 0)`
    /// marks the loaded tag poison and folds the match to `unreachable`;
    /// the shared well-formedness guard must drop it.
    #[test]
    fn test_attach_tag_range_zero_variants_is_noop() {
        let context = Context::create();
        let ir = load_int_and_ir(&context, 32, 0);
        assert!(
            !ir.contains("!range"),
            "a zero-variant tag must attach no range; got:\n{ir}"
        );
    }

    /// Emit an `iN` load, call [`attach_int_range`] directly with
    /// `(lo, hi_exclusive)`, and return the module IR. Exercises the
    /// well-formedness guard on its own frontier rather than only
    /// through a caller that pre-filters its endpoints.
    fn int_range_ir(context: &Context, bit_width: u32, lo: u64, hi_exclusive: u64) -> String {
        let module = context.create_module("int_range_guard_test");
        let builder = context.create_builder();
        let int_ty = context
            .custom_width_int_type(std::num::NonZeroU32::new(bit_width).expect("non-zero width"))
            .expect("valid integer width");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = int_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_v", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let ptr = f.get_nth_param(0).expect("param 0").into_pointer_value();
        let loaded = builder.build_load(int_ty, ptr, "v").expect("load");
        let inst = loaded
            .into_int_value()
            .as_instruction()
            .expect("a load lowers to an instruction");
        attach_int_range(context, inst, bit_width, lo, hi_exclusive).expect("attach must succeed");
        builder.build_return(Some(&loaded)).expect("ret");
        // A malformed `!range` is exactly what the verifier catches, so a
        // guard that lets one through must fail here and not only on the
        // substring assertions.
        module.verify().expect("the module must stay verifiable");
        module.print_to_string().to_string()
    }

    /// The full-range case: `hi_exclusive == 2^bit_width` with `lo == 0`
    /// truncates to `!{i8 0, i8 0}`, the empty set LangRef forbids. It
    /// constrains nothing anyway, so it is dropped.
    #[test]
    fn test_attach_int_range_hi_equals_representable_is_noop() {
        let context = Context::create();
        let ir = int_range_ir(&context, 8, 0, 256);
        assert!(
            !ir.contains("!range"),
            "a full-width range must attach nothing; got:\n{ir}"
        );
    }

    /// The same endpoint with a non-zero `lo` truncates to the *wrapping*
    /// form `!{i8 5, i8 0}`, which LLVM accepts. It is still dropped: the
    /// bound it would state is the one the type already gives, and
    /// keeping the guard uniform is what makes the `lo == 0` case
    /// impossible to reach by accident.
    #[test]
    fn test_attach_int_range_hi_equals_representable_nonzero_lo_is_noop() {
        let context = Context::create();
        let ir = int_range_ir(&context, 8, 5, 256);
        assert!(
            !ir.contains("!range"),
            "the full-width case is dropped whatever `lo` is; got:\n{ir}"
        );
    }

    /// An empty interval (`lo == hi`) marks the loaded value poison. It
    /// must never reach the IR, at any width — including the 64-bit one
    /// the representability test exempts.
    #[test]
    fn test_attach_int_range_lo_equal_hi_is_noop() {
        let context = Context::create();
        assert!(!int_range_ir(&context, 32, 5, 5).contains("!range"));
        assert!(!int_range_ir(&context, 64, 0, 0).contains("!range"));
    }

    /// An inverted pair (`lo > hi`) is LLVM's wrapping form — well-formed
    /// but not what any caller here means — so it is dropped rather than
    /// transcribed into a claim nobody proved.
    #[test]
    fn test_attach_int_range_inverted_endpoints_is_noop() {
        let context = Context::create();
        let ir = int_range_ir(&context, 32, 100, 4);
        assert!(
            !ir.contains("!range"),
            "an inverted pair must attach nothing; got:\n{ir}"
        );
    }

    /// The guard must not over-suppress: a well-formed, strictly-inside
    /// pair still lands, endpoints and all.
    #[test]
    fn test_attach_int_range_well_formed_pair_is_attached_with_its_endpoints() {
        let context = Context::create();
        let ir = int_range_ir(&context, 32, 0, 255);
        assert!(ir.contains("!range"), "expected a range; got:\n{ir}");
        assert!(
            ir.contains("i32 0, i32 255"),
            "the node must carry the endpoints asked for; got:\n{ir}"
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
