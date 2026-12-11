//! `!range` metadata on integer / bool / enum-tag loads.
//!
//! The metadata tells LLVM the loaded integer takes values in `[lo, hi)` —
//! strictly half-open — which lets it drop redundant zero/sign extensions,
//! fold downstream comparisons (`v < hi` → `true`) and pick a `jmp_table` over
//! chained `cmp+je` for `match` / `switch`.
//!
//! Only **representation-invariant** bounds live here: a `Bool` byte is `0` or
//! `1`, a `Char` word a Unicode scalar, an RTTI tag an index into the type
//! table. Such a bound holds on every execution of the load, which is what
//! `!range` asserts — LLVM may move a speculatable load and the metadata
//! travels with it. The flow-sensitive intervals sema proves at a call argument
//! or a `Div`/`Mod` operand are a different kind of fact, announced at their
//! own site (`@llvm.assume`) instead; the metadata page develops why.
//!
//! **A bounded field's window is not one of them.** The window is a promise about
//! the stores that pass the store check, and a load can see a value that never
//! did: a write through a raw address or from foreign code, and the zero an
//! object starts with before any constructor has stored into the field. A wrong
//! `!range` is `poison` on every use of the load, so the field read stays
//! unannotated and the interval analysis alone reads the window. The parameter
//! and result of a function carry theirs as `range` attributes instead, where the
//! promise is about the calls this program emits and nothing else reaches.
//!
//! The endpoints are emitted at the **annotated value's own width**
//! (`int_operand_of_width`), never a fixed `i64` — a wrong width here is silent
//! all the way down: LLVM attaches it, the module verifies, and a consumer reads
//! a different number or skips the property as unrecognised.

use std::num::NonZeroU32;

use axle_common::abi::llvm_md;
use axle_hir::HirType;

use axle_codegen_llvm_kernel::annotate::MdBuilder;
use axle_codegen_llvm_kernel::ir::{Instruction, Value};

use crate::error::CodegenError;

/// Storage width of `Bool` in memory (Axle stores bool as `i8`).
const BOOL_STORAGE_WIDTH: u32 = 8;
/// Storage width of `Char` (Axle's `Char` is a Unicode scalar, lowered to `i32`).
const CHAR_STORAGE_WIDTH: u32 = 32;
/// Exclusive upper bound for `Bool` payload (`0` or `1`).
const BOOL_RANGE_HI_EXCLUSIVE: u64 = 2;
/// Exclusive upper bound for a Unicode scalar value: the surrogate gap
/// `[U+D800..U+E000)` is not one contiguous range, so this is the tightest
/// single range.
const CHAR_RANGE_HI_EXCLUSIVE: u64 = 0x0011_0000;

/// The half-open range a load of a given storage width is known to stay in.
#[derive(Clone, Copy)]
struct LoadRange {
    /// Storage width of the load the range applies to.
    storage_bits: u32,
    lo: u64,
    hi_exclusive: u64,
}

impl LoadRange {
    const BOOL: Self = Self {
        storage_bits: BOOL_STORAGE_WIDTH,
        lo: 0,
        hi_exclusive: BOOL_RANGE_HI_EXCLUSIVE,
    };
    const CHAR: Self = Self {
        storage_bits: CHAR_STORAGE_WIDTH,
        lo: 0,
        hi_exclusive: CHAR_RANGE_HI_EXCLUSIVE,
    };
}

/// Build the `!{ i<N> lo, i<N> hi }` node and stamp it on `inst`.
///
/// The single owner of `!range` well-formedness: a pair not expressible as a
/// non-empty forward interval in `bit_width` bits is dropped to a no-op, so
/// callers hand over the bound they proved and need no guard.
pub(in crate::hir_codegen) fn attach_int_range<'ctx>(
    md: MdBuilder<'ctx>,
    inst: Instruction<'ctx>,
    bit_width: u32,
    lo: u64,
    hi_exclusive: u64,
) -> Result<(), CodegenError> {
    // A zero width names no integer; only `i1` to `i64` reach here, so this is
    // a no-op rather than a panic.
    let Some(nz_bits) = NonZeroU32::new(bit_width) else {
        return Ok(());
    };
    // `const_int` silently truncates an out-of-width endpoint, stating an
    // interval nobody proved, so both must be *strictly* under `2^bit_width`;
    // a full range constrains nothing and is dropped.
    if bit_width < 64 {
        let representable = 1u64 << bit_width;
        if lo >= representable || hi_exclusive >= representable {
            return Ok(());
        }
    }
    // `lo == hi` is the empty set, which LLVM reads as poison and folds every
    // dependent path to `unreachable`; an inverted pair is its wrapping form,
    // not what a caller means.
    if lo >= hi_exclusive {
        return Ok(());
    }
    // Both endpoints are minted at the loaded value's width; one LLVM does not
    // hold costs the hint, not the build.
    let (Some(lo_md), Some(hi_md)) = (
        md.int_operand_of_width(nz_bits, lo),
        md.int_operand_of_width(nz_bits, hi_exclusive),
    ) else {
        return Ok(());
    };
    md.stamp(inst, llvm_md::KIND_RANGE, &[lo_md, hi_md])?;
    Ok(())
}

/// Attach the `!range` the language fixes for `hir_ty` to the load that
/// produced `value`: `Bool` (i8 `[0, 2)`) and `Char` (i32 `[0, 0x110000)`),
/// every other type a no-op. A no-op as well when `value` is not a load at the
/// expected storage width (a constant, an already-narrowed value).
pub(in crate::hir_codegen) fn attach_for_hir_load<'ctx>(
    md: MdBuilder<'ctx>,
    value: Value<'ctx>,
    hir_ty: &HirType,
) -> Result<(), CodegenError> {
    match hir_ty {
        HirType::Bool => attach_fixed_range(md, value, LoadRange::BOOL),
        HirType::Char => attach_fixed_range(md, value, LoadRange::CHAR),
        // Only `bool` and `char` have a value range narrower than their storage
        // that the load itself guarantees; a bounded integer's window is a
        // promise its stores keep, not one a foreign write is held to.
        HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::HeapWeak(_)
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
        | HirType::Error => Ok(()),
    }
}

/// Stamp `range` on the load defining `value`, only when that load has the
/// range's storage width: a constant, a narrowed value or a non-load would
/// carry the metadata meaninglessly or misattached.
fn attach_fixed_range<'ctx>(
    md: MdBuilder<'ctx>,
    value: Value<'ctx>,
    range: LoadRange,
) -> Result<(), CodegenError> {
    let Some(iv) = value.as_int() else {
        return Ok(());
    };
    if iv.bits() != range.storage_bits {
        return Ok(());
    }
    let Some(inst) = value.defining_load() else {
        return Ok(());
    };
    attach_int_range(md, inst, range.storage_bits, range.lo, range.hi_exclusive)
}

#[cfg(test)]
mod int_range_tests {
    use axle_common::IntBits;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;

    /// Emit an `iN` load, call [`attach_int_range`] directly with
    /// `(lo, hi_exclusive)`, and return the module IR. Exercises the
    /// well-formedness guard on its own frontier rather than only
    /// through a caller that pre-filters its endpoints.
    fn int_range_ir(context: &Context, bit_width: u32, lo: u64, hi_exclusive: u64) -> String {
        let module = context.open_module("int_range_guard_test");
        let builder = context.open_builder();
        let int_ty = context
            .types()
            .int_of_width(bit_width)
            .expect("valid integer width");
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(int_ty);
        let f = module.declare_function("load_v", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let ptr = f.param(0).and_then(Value::as_pointer).expect("param 0");
        let loaded = builder.ir().load(int_ty, ptr, "v").expect("load");
        let inst = loaded
            .instruction()
            .expect("a load lowers to an instruction");
        attach_int_range(MdBuilder::new(context), inst, bit_width, lo, hi_exclusive)
            .expect("attach must succeed");
        builder.ir().ret(Some(loaded.into())).expect("ret");
        // A malformed `!range` is exactly what the verifier catches, so a
        // guard that lets one through must fail here and not only on the
        // substring assertions.
        module.verify().expect("the module must stay verifiable");
        module.ir_text()
    }

    /// The full-range case: `hi_exclusive == 2^bit_width` with `lo == 0`
    /// truncates to `!{i8 0, i8 0}`, the empty set LangRef forbids. It
    /// constrains nothing anyway, so it is dropped.
    #[test]
    fn test_attach_int_range_hi_equals_representable_is_noop() {
        let context = Context::new();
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
        let context = Context::new();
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
        let context = Context::new();
        assert!(!int_range_ir(&context, 32, 5, 5).contains("!range"));
        assert!(!int_range_ir(&context, 64, 0, 0).contains("!range"));
    }

    /// An inverted pair (`lo > hi`) is LLVM's wrapping form — well-formed
    /// but not what any caller here means — so it is dropped rather than
    /// transcribed into a claim nobody proved.
    #[test]
    fn test_attach_int_range_inverted_endpoints_is_noop() {
        let context = Context::new();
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
        let context = Context::new();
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
        let module = context.open_module("hir_load_range_test");
        let builder = context.open_builder();
        let int_ty = context
            .types()
            .int_of_width(bit_width)
            .expect("valid integer width");
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(int_ty);
        let f = module.declare_function("load_typed", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let ptr = f.param(0).and_then(Value::as_pointer).expect("param 0");
        let loaded = builder
            .ir()
            .load(int_ty, ptr, "v")
            .expect("build_load must succeed");
        attach_for_hir_load(MdBuilder::new(context), loaded.into(), hir_ty)
            .expect("attach hir range");
        builder
            .ir()
            .ret(Some(loaded.into()))
            .expect("build_return must succeed");
        module.ir_text()
    }

    /// A `Bool` load (`i8`) is stamped with the `[0, 2)` range node.
    /// LLVM prints the operand tuple as a referenced node, so assert on
    /// the `!range` presence and the `{i8 0, i8 2}` operand text
    /// separately.
    #[test]
    fn test_attach_for_hir_load_bool_stamps_i8_range() {
        let context = Context::new();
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
        let context = Context::new();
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
        let context = Context::new();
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
        let context = Context::new();
        let module = context.open_module("int_range_zero_test");
        let builder = context.open_builder();
        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(i32_ty);
        let f = module.declare_function("load_v", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let ptr = f.param(0).and_then(Value::as_pointer).expect("param 0");
        let loaded = builder.ir().load(i32_ty, ptr, "v").expect("load");
        let inst = loaded.instruction().expect("load lowers to an instruction");
        attach_int_range(MdBuilder::new(&context), inst, 0, 0, 4).expect("no-op attach");
        builder.ir().ret(Some(loaded.into())).expect("ret");
        let ir = module.ir_text();
        assert!(
            !ir.contains("!range"),
            "zero-width range must be a no-op; got:\n{ir}"
        );
    }
}
