//! The `unsafe` `getelementptr` family — position guard, the `inbounds`
//! flag, byte-granular stepping, and the `BuilderError` → `IrError` map.
//!
//! The in-bounds obligation is the caller's and no test can discharge it.
//! What *is* testable is the mechanism these wrappers own, and each part
//! of it hides a real miscompile:
//! - the block-position guard (a GEP appended after a terminator),
//! - `inbounds` actually reaching the IR (and `gep` actually *not*
//!   emitting it — the two differ only in what LLVM may assume),
//! - `byte_gep` stepping over `i8` (a pointee-scaled step turns an offset
//!   of −8 bytes into −64 and reads outside the allocation),
//! - the error map keeping an unrelated `BuilderError` instead of
//!   relabelling it as a shape violation.
//!
//! Calls into the family sit in `unsafe` blocks: propagating the
//! obligation to the caller is the whole point of the signature, and a
//! test is a caller like any other.

// The crate's `deny(unsafe_code)` reaches here too, and it must: the tests
// are the only place outside `builder/gep.rs` that may call the family, and
// each `unsafe` block below carries the bounds reasoning its call needs.
// This is the test mirror of that module's exemption, not a second one —
// no production module may repeat it.
#![allow(unsafe_code)]

use axle_common::IntBits;

use super::i64_fn_fixture;
use crate::ir::{Context, ElemGep, IrError};
use crate::types::{array_type_of, Packing};
use crate::widths::SignFill;

#[test]
fn test_gep_in_bounds_on_an_array_emits_an_inbounds_gep() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let arr_ty = array_type_of(i64t, 4).unwrap();
    let fb = builder.ir();

    let base = fb.alloca_in_entry(arr_ty, "arr").unwrap();
    // SAFETY (test): `base` is a 4-element allocation and index 2 is inside it.
    let elem = unsafe {
        fb.gep_in_bounds(
            arr_ty,
            base,
            &[i64t.const_zero(), i64t.const_bits(2, SignFill::Zeroed)],
            "e",
        )
    }
    .unwrap();
    fb.store(elem, i64t.const_bits(7, SignFill::Zeroed))
        .unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    assert!(
        ir.contains("getelementptr inbounds"),
        "the inbounds flag is what lets LLVM fold the arithmetic: dropping it \
         is a silent pessimisation — IR was:\n{ir}"
    );
    assert!(
        ir.contains("[4 x i64]"),
        "the pointee type the caller passed must drive the GEP — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_gep_without_inbounds_omits_the_inbounds_flag() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let arr_ty = array_type_of(i64t, 4).unwrap();
    let fb = builder.ir();

    let base = fb.alloca_in_entry(arr_ty, "arr").unwrap();
    // SAFETY (test): the address is formed but never dereferenced.
    let elem = unsafe {
        fb.gep(
            arr_ty,
            base,
            &[i64t.const_zero(), i64t.const_bits(2, SignFill::Zeroed)],
            "e",
        )
    }
    .unwrap();
    fb.store(elem, i64t.const_bits(7, SignFill::Zeroed))
        .unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    assert!(ir.contains("getelementptr"), "IR was:\n{ir}");
    // The differential that matters: `gep` exists precisely because the caller
    // cannot prove the bound. A copy-paste that routed it to the inbounds
    // builder would hand LLVM a licence to fold on a promise nobody made —
    // undefined behaviour, not a wrong address.
    assert!(
        !ir.contains("inbounds"),
        "the non-inbounds form must not emit `inbounds` — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_gep_in_bounds_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let base = fb.alloca_in_entry(i64t, "s").unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    // SAFETY (test): the call must fail before emitting anything.
    let r = unsafe { fb.gep_in_bounds(i64t, base, &[i64t.const_zero()], "g") };
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "gep on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_gep_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let base = fb.alloca_in_entry(i64t, "s").unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    // The non-inbounds form wires its own guard: it needs its own proof.
    // SAFETY (test): the call must fail before emitting anything.
    let r = unsafe { fb.gep(i64t, base, &[i64t.const_zero()], "g") };
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "gep on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_byte_gep_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let base = fb.alloca_in_entry(i64t, "s").unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    // `byte_gep` delegates to `gep_in_bounds`, so it inherits the guard —
    // an inlined re-implementation that skipped it would show up here.
    // SAFETY (test): the call must fail before emitting anything.
    let r = unsafe { fb.byte_gep(base, i64t.const_zero(), "hdr") };
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "gep on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_byte_gep_negative_offset_steps_back_by_bytes_not_elements() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    // The header shape a refcount / length read walks: an i64 slot in front of
    // the user-visible payload.
    let obj_ty = ctx.types().struct_of(
        &[i64t.into(), array_type_of(i64t, 4).unwrap().into()],
        Packing::Padded,
    );
    let fb = builder.ir();

    let obj = fb.alloca_in_entry(obj_ty, "obj").unwrap();
    let data = fb.struct_gep(obj_ty, obj, 1, "data").unwrap();
    // SAFETY (test): `data` points at field 1 of `obj`, so stepping back 8
    // bytes lands on field 0 — inside the same allocation.
    let hdr = unsafe {
        fb.byte_gep(
            data.ptr(),
            i64t.const_bits((-8i64) as u64, SignFill::SignExtended),
            "hdr",
        )
    }
    .unwrap();
    fb.store(hdr, i64t.const_bits(1, SignFill::Zeroed)).unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    // Spelled `i8` so the index IS the byte count. Over `i64` the same −8
    // would scale to −64 bytes and read before the allocation entirely.
    assert!(
        ir.contains("getelementptr inbounds i8"),
        "byte_gep must step over i8 so its offset stays a byte count — IR was:\n{ir}"
    );
    assert!(
        ir.contains("i64 -8"),
        "the negative offset must reach the IR verbatim — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_byte_gep_positive_offset_lands_mid_element() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let arr_ty = array_type_of(i64t, 4).unwrap();
    let fb = builder.ir();

    let base = fb.alloca_in_entry(arr_ty, "buf").unwrap();
    // 4 is not a multiple of the i64 element size: an element-scaled step
    // could not express this address at all, so it pins byte granularity.
    // SAFETY (test): byte 4 is inside a 32-byte allocation.
    let mid = unsafe { fb.byte_gep(base, i64t.const_bits(4, SignFill::Zeroed), "mid") }.unwrap();
    fb.store(mid, i32t.const_bits(1, SignFill::Zeroed)).unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    assert!(
        ir.contains("getelementptr inbounds i8") && ir.contains("i64 4"),
        "IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_gep_in_bounds_without_a_positioned_builder_keeps_the_builder_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let base = builder.ir().alloca_in_entry(i64t, "s").unwrap();

    // An unpositioned builder is NOT a terminated block: `is_terminated()` is
    // false there, so the Shape guard passes and inkwell's own UnsetPosition
    // is the error that surfaces. The map must let it through untouched — a
    // catch-all that relabelled everything as `Shape` would lose the cause.
    let fresh = ctx.open_builder();
    let unpositioned = fresh.ir();
    // SAFETY (test): the call must fail before emitting anything.
    let r = unsafe { unpositioned.gep_in_bounds(i64t, base, &[i64t.const_zero()], "g") };

    assert!(
        matches!(r, Err(IrError::Builder(_))),
        "an unrelated builder error must keep its cause, got {r:?}"
    );
}

#[test]
fn test_gep_without_a_positioned_builder_keeps_the_builder_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let base = builder.ir().alloca_in_entry(i64t, "s").unwrap();

    let fresh = ctx.open_builder();
    let unpositioned = fresh.ir();
    // SAFETY (test): the call must fail before emitting anything.
    let r = unsafe { unpositioned.gep(i64t, base, &[i64t.const_zero()], "g") };

    assert!(matches!(r, Err(IrError::Builder(_))));
}

#[test]
fn test_byte_gep_without_a_positioned_builder_keeps_the_builder_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let base = builder.ir().alloca_in_entry(i64t, "s").unwrap();

    let fresh = ctx.open_builder();
    let unpositioned = fresh.ir();
    // SAFETY (test): the call must fail before emitting anything.
    let r = unsafe { unpositioned.byte_gep(base, i64t.const_zero(), "hdr") };

    assert!(matches!(r, Err(IrError::Builder(_))));
}

#[test]
fn test_element_gep_inline_emits_two_index_gep_on_the_array_type() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let arr_ty = array_type_of(i64t, 4).unwrap();
    let fb = builder.ir();

    let base = fb.alloca_in_entry(arr_ty, "arr").unwrap();
    let shape = ElemGep::Inline(arr_ty);
    // SAFETY (test): `base` is a 4-element allocation; index 2 is inside it.
    let elem =
        unsafe { fb.element_gep(shape, base, i64t.const_bits(2, SignFill::Zeroed), "e") }.unwrap();
    fb.store_at(elem, i64t.const_bits(7, SignFill::Zeroed))
        .unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    // The inline shape walks through the array type with a leading 0 index.
    assert!(
        ir.contains("getelementptr inbounds [4 x i64]"),
        "inline element_gep must GEP through the [N x T] array type — IR:\n{ir}"
    );
    assert!(
        ir.contains("i32 0, i64 2"),
        "inline element_gep must lead with the fixed i32 0 outer index — IR:\n{ir}"
    );
    assert!(shape.is_inline() && shape.pointee() == arr_ty.into());
    assert_valid!(module);
}

#[test]
fn test_element_gep_flat_emits_single_index_gep_on_the_element_type() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    // A flat heap buffer: an opaque pointer to i64 elements.
    let base = fb.alloca_in_entry(fb.pointer_type(), "buf").unwrap();
    let buf = crate::downcast::expect_ptr(
        fb.load(fb.pointer_type(), base, "p").unwrap().into(),
        "loaded a pointer",
    )
    .unwrap();
    let shape = ElemGep::Flat(i64t.into());
    // SAFETY (test): the address is formed but never dereferenced.
    let elem =
        unsafe { fb.element_gep(shape, buf, i64t.const_bits(3, SignFill::Zeroed), "e") }.unwrap();
    let _ = fb.store_at(elem, i64t.const_bits(7, SignFill::Zeroed));
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    // The flat shape strides by the element type with a single index — no
    // leading 0, and the pointee is the scalar element, not an array.
    assert!(
        ir.contains("getelementptr inbounds i64"),
        "flat element_gep must stride by the element type — IR:\n{ir}"
    );
    assert!(
        !ir.contains("i32 0, i64 3"),
        "flat element_gep must NOT emit the two-index [0, i] form — IR:\n{ir}"
    );
    assert!(!shape.is_inline() && shape.pointee() == i64t.into());
    assert_valid!(module);
}
