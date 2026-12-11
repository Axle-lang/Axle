//! `int_resize` — the width-resizing cast whose direction is a property of
//! the operands rather than of the call site.
//!
//! One wrapper stands for three LLVM opcodes plus a no-op, and each
//! wrong choice is a silent miscompile with valid IR to show for it: a
//! `zext` where a `sext` was meant turns a negative index into a huge
//! positive one; a hard-wired direction truncates where it should widen.
//! LLVM will not complain about any of them, so every direction gets its
//! own opcode assertion — a test that only checked the result *type*
//! would pass on all four bugs.

use axle_common::IntBits;

use crate::compare::Signedness;
use crate::ir::{Context, Value};
use crate::tests::{i64_fn_fixture, opcode_of};

#[test]
fn test_int_resize_to_a_narrower_type_emits_trunc() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let narrowed = fb
        .int_resize(p, i32t, Signedness::Signed, "narrow")
        .unwrap();

    assert_eq!(narrowed.repr(), i32t);
    assert!(
        narrowed
            .instruction()
            .is_some_and(|i| i.text().contains(" trunc ")),
        "narrowing truncates whatever the sign flag says: sign only decides how \
         a *widening* fills the new high bits"
    );

    let back = fb.int_s_extend(narrowed, i64t, "back").unwrap();
    fb.ret(Some(back.into())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_resize_signed_widening_emits_sext() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let widened = fb
        .int_resize(narrow, i64t, Signedness::Signed, "w")
        .unwrap();

    assert_eq!(widened.repr(), i64t);
    assert!(
        widened
            .instruction()
            .is_some_and(|i| i.text().contains(" sext ")),
        "is_signed = true must sign-extend: a zext here turns every negative \
         value into a huge positive one, with perfectly valid IR"
    );

    fb.ret(Some(widened.into())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_resize_unsigned_widening_emits_zext() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let widened = fb
        .int_resize(narrow, i64t, Signedness::Unsigned, "w")
        .unwrap();

    assert_eq!(widened.repr(), i64t);
    assert!(
        widened
            .instruction()
            .is_some_and(|i| i.text().contains(" zext ")),
        "is_signed = false must zero-extend: a sext here corrupts every value \
         with the high bit set"
    );

    fb.ret(Some(widened.into())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_resize_same_width_hands_back_the_operand() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let same = fb.int_resize(p, i64t, Signedness::Signed, "same").unwrap();

    // A same-width cast emits nothing at all. Anything else — a bitcast, a
    // zext-to-self — would be a wasted instruction that also breaks callers
    // reasoning about the operand's identity.
    assert_eq!(
        same, p,
        "a same-width cast must return the operand untouched"
    );
    fb.ret(Some(same.into())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_resize_sign_flag_only_changes_the_widening_direction() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    // The differential in one function: same operand, same target width, the
    // flag alone decides. A wrapper that dropped `is_signed` on the floor
    // would emit the same opcode twice here and go red.
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let signed = fb
        .int_resize(narrow, i64t, Signedness::Signed, "s")
        .unwrap();
    let unsigned = fb
        .int_resize(narrow, i64t, Signedness::Unsigned, "u")
        .unwrap();

    assert_ne!(
        signed.instruction().map(opcode_of),
        unsigned.instruction().map(opcode_of),
        "the sign flag must reach the emitted opcode"
    );

    let out = fb.int_add(signed, unsigned, "out").unwrap();
    fb.ret(Some(out.into())).unwrap();

    let ir = module.ir_text();
    assert!(
        ir.contains("sext i32") && ir.contains("zext i32"),
        "both directions must appear — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_int_resize_narrowing_ignores_the_sign_flag() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    // The mirror of the widening differential: narrowing has no sign to honour,
    // so both flags must land on the same `trunc`.
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let signed = fb.int_resize(p, i32t, Signedness::Signed, "s").unwrap();
    let unsigned = fb.int_resize(p, i32t, Signedness::Unsigned, "u").unwrap();

    assert_eq!(
        signed.instruction().map(opcode_of).as_deref(),
        Some("trunc")
    );
    assert_eq!(
        unsigned.instruction().map(opcode_of).as_deref(),
        Some("trunc")
    );

    let sum = fb.int_add(signed, unsigned, "sum").unwrap();
    let out = fb.int_z_extend(sum, i64t, "out").unwrap();
    fb.ret(Some(out.into())).unwrap();
    assert_valid!(module);
}
