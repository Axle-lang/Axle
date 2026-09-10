//! `int_cast_sign_flag` — the width-resizing cast whose direction is a
//! property of the operands rather than of the call site.
//!
//! One wrapper stands for three LLVM opcodes plus a no-op, and each
//! wrong choice is a silent miscompile with valid IR to show for it: a
//! `zext` where a `sext` was meant turns a negative index into a huge
//! positive one; a hard-wired direction truncates where it should widen.
//! LLVM will not complain about any of them, so every direction gets its
//! own opcode assertion — a test that only checked the result *type*
//! would pass on all four bugs.

use inkwell::context::Context;
use inkwell::values::InstructionOpcode;

use super::i64_fn_fixture;
use crate::ir::FnBuilder;

#[test]
fn test_int_cast_sign_flag_to_a_narrower_type_emits_trunc() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let narrowed = fb.int_cast_sign_flag(p, i32t, true, "narrow").unwrap();

    assert_eq!(narrowed.get_type(), i32t);
    assert_eq!(
        narrowed.as_instruction().map(|i| i.get_opcode()),
        Some(InstructionOpcode::Trunc),
        "narrowing truncates whatever the sign flag says: sign only decides how \
         a *widening* fills the new high bits"
    );

    let back = fb.int_s_extend(narrowed, i64t, "back").unwrap();
    fb.ret(Some(&back)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_cast_sign_flag_signed_widening_emits_sext() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let widened = fb.int_cast_sign_flag(narrow, i64t, true, "w").unwrap();

    assert_eq!(widened.get_type(), i64t);
    assert_eq!(
        widened.as_instruction().map(|i| i.get_opcode()),
        Some(InstructionOpcode::SExt),
        "is_signed = true must sign-extend: a zext here turns every negative \
         value into a huge positive one, with perfectly valid IR"
    );

    fb.ret(Some(&widened)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_cast_sign_flag_unsigned_widening_emits_zext() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let widened = fb.int_cast_sign_flag(narrow, i64t, false, "w").unwrap();

    assert_eq!(widened.get_type(), i64t);
    assert_eq!(
        widened.as_instruction().map(|i| i.get_opcode()),
        Some(InstructionOpcode::ZExt),
        "is_signed = false must zero-extend: a sext here corrupts every value \
         with the high bit set"
    );

    fb.ret(Some(&widened)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_cast_sign_flag_same_width_hands_back_the_operand() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let same = fb.int_cast_sign_flag(p, i64t, true, "same").unwrap();

    // A same-width cast emits nothing at all. Anything else — a bitcast, a
    // zext-to-self — would be a wasted instruction that also breaks callers
    // reasoning about the operand's identity.
    assert_eq!(
        same, p,
        "a same-width cast must return the operand untouched"
    );
    fb.ret(Some(&same)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_int_cast_sign_flag_sign_flag_only_changes_the_widening_direction() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // The differential in one function: same operand, same target width, the
    // flag alone decides. A wrapper that dropped `is_signed` on the floor
    // would emit the same opcode twice here and go red.
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let signed = fb.int_cast_sign_flag(narrow, i64t, true, "s").unwrap();
    let unsigned = fb.int_cast_sign_flag(narrow, i64t, false, "u").unwrap();

    assert_ne!(
        signed.as_instruction().map(|i| i.get_opcode()),
        unsigned.as_instruction().map(|i| i.get_opcode()),
        "the sign flag must reach the emitted opcode"
    );

    let out = fb.int_add(signed, unsigned, "out").unwrap();
    fb.ret(Some(&out)).unwrap();

    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("sext i32") && ir.contains("zext i32"),
        "both directions must appear — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_int_cast_sign_flag_narrowing_ignores_the_sign_flag() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // The mirror of the widening differential: narrowing has no sign to honour,
    // so both flags must land on the same `trunc`.
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let signed = fb.int_cast_sign_flag(p, i32t, true, "s").unwrap();
    let unsigned = fb.int_cast_sign_flag(p, i32t, false, "u").unwrap();

    assert_eq!(
        signed.as_instruction().map(|i| i.get_opcode()),
        Some(InstructionOpcode::Trunc)
    );
    assert_eq!(
        unsigned.as_instruction().map(|i| i.get_opcode()),
        Some(InstructionOpcode::Trunc)
    );

    let sum = fb.int_add(signed, unsigned, "sum").unwrap();
    let out = fb.int_z_extend(sum, i64t, "out").unwrap();
    fb.ret(Some(&out)).unwrap();
    assert_valid!(module);
}
