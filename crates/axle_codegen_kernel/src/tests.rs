//! `verify()`-backed tests for the IR-assembly kernel.
//!
//! Each diamond test builds a tiny `fn f(i64) -> i64` through [`FnBuilder`]
//! / [`Diamond`] and asserts the module passes `module.verify()` — the only
//! check that catches invalid-but-linkable IR (an empty φ, a fallthrough
//! into an unterminated block, a φ with a wrong predecessor). The φ-seal is
//! the kernel's highest-risk path, so all four live-shapes are exercised.

use crate::{Diamond, FnBuilder, IrError};
use inkwell::context::Context;
use inkwell::AddressSpace;
use inkwell::IntPredicate;

/// Assert the module is valid IR, printing it on failure.
macro_rules! assert_valid {
    ($module:expr) => {
        assert!(
            $module.verify().is_ok(),
            "module.verify() rejected the IR:\n{}",
            $module.print_to_string().to_string()
        );
    };
}

#[test]
fn diamond_both_branches_live_seals_a_two_incoming_phi() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[i64t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let param = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(IntPredicate::NE, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    fb.position(then_bb);
    let tv = i64t.const_int(10, false);
    fb.br(merge_bb).unwrap();
    fb.position(else_bb);
    let ev = i64t.const_int(20, false);
    fb.br(merge_bb).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(tv.into()), Some(then_bb)),
        (Some(ev.into()), Some(else_bb)),
        "phi",
    )
    .unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_both_live_identical_value_skips_the_phi() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[i64t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let param = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(IntPredicate::NE, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // The same SSA value flows out of both arms (a constant is uniqued),
    // so seal must return the bare value and emit no φ.
    let v = i64t.const_int(7, false);
    fb.position(then_bb);
    fb.br(merge_bb).unwrap();
    fb.position(else_bb);
    fb.br(merge_bb).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(v.into()), Some(then_bb)),
        (Some(v.into()), Some(else_bb)),
        "phi",
    )
    .unwrap();
    let bare: inkwell::values::BasicValueEnum = v.into();
    assert_eq!(
        out, bare,
        "identical-value diamond must return the bare value"
    );
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_one_live_arm_seals_a_single_incoming_phi() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[i64t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let param = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(IntPredicate::NE, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // `then` returns early (dead at the merge); only `else` reaches it.
    fb.position(then_bb);
    fb.ret(Some(&i64t.const_int(1, false))).unwrap();
    fb.position(else_bb);
    let ev = i64t.const_int(20, false);
    fb.br(merge_bb).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        (None, None),
        (Some(ev.into()), Some(else_bb)),
        "phi",
    )
    .unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_both_dead_caps_merge_with_unreachable() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[i64t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let param = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(IntPredicate::NE, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // Both arms return early — the merge is unreachable.
    fb.position(then_bb);
    fb.ret(Some(&i64t.const_int(1, false))).unwrap();
    fb.position(else_bb);
    fb.ret(Some(&i64t.const_int(2, false))).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(&fb, i64t.into(), (None, None), (None, None), "phi").unwrap();
    // seal returns a typed zero and caps the block with `unreachable`; the
    // value is unused but must be well-typed so the caller's slot is valid.
    assert!(out.is_int_value());

    assert_valid!(module);
}

#[test]
fn diamond_value_without_exit_block_is_a_shape_error() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let v = i64t.const_int(1, false);
    // A branch claims a value but hands no live exit block: a caller bug,
    // surfaced as a typed Shape error rather than an unwrap.
    let r = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(v.into()), None),
        (None, None),
        "phi",
    );
    assert!(matches!(r, Err(IrError::Shape(_))));
}

#[test]
fn append_without_a_positioned_function_is_a_shape_error() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    // No insert block → no enclosing function → Shape error, not a panic.
    assert!(matches!(fb.append("x"), Err(IrError::Shape(_))));
    assert!(matches!(fb.current_function(), Err(IrError::Shape(_))));
}

#[test]
fn phi_with_zero_incomings_is_a_shape_error() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);
    // A zero-incoming φ is invalid IR. The guard must be a typed Shape error
    // in EVERY build profile — a debug_assert! would compile out in release
    // and ship the invalid φ. (This test is only writable because the guard
    // returns instead of panicking.)
    assert!(matches!(
        fb.phi(i64t.into(), &[], "p"),
        Err(IrError::Shape(_))
    ));
}

#[test]
fn is_terminated_flips_after_a_terminator() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    assert!(!fb.is_terminated(), "fresh block has no terminator");
    fb.ret(Some(&i64t.const_zero())).unwrap();
    assert!(fb.is_terminated(), "block is terminated after ret");
}

#[test]
fn struct_gep_out_of_range_is_a_shape_error() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let f = module.add_function("f", i64t.fn_type(&[], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let st = ctx.struct_type(&[i64t.into()], false);
    let ptr = fb.alloca(st, "s").unwrap();
    // Field 5 on a 1-field struct → out of range → Shape error, not a panic.
    assert!(matches!(
        fb.struct_gep(st, ptr, 5, "oob"),
        Err(IrError::Shape(_))
    ));
    // Field 0 is valid.
    assert!(fb.struct_gep(st, ptr, 0, "ok").is_ok());
}

#[test]
fn new_arithmetic_and_pointer_ops_build_valid_ir() {
    // Exercise the ops added for codegen adoption in one verifiable function:
    // fn f(i64) -> i64 { let s = alloca i64; is_null(&s) ? ... using
    // add/sub/mul/nsw_add/and/select/ptr_to_int/z-ext/s-ext }.
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let f = module.add_function("f", i64t.fn_type(&[i32t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let widened = fb.int_s_extend(p, i64t, "sext").unwrap();
    let zwidened = fb.int_z_extend(p, i64t, "zext").unwrap();
    let sum = fb.int_add(widened, zwidened, "add").unwrap();
    let diff = fb.int_sub(sum, i64t.const_int(1, false), "sub").unwrap();
    let prod = fb.int_mul(diff, i64t.const_int(2, false), "mul").unwrap();
    let bumped = fb
        .int_nsw_add(prod, i64t.const_int(1, false), "nsw")
        .unwrap();
    let masked = fb.and(bumped, i64t.const_int(0xff, false), "and").unwrap();

    let slot = fb.alloca(i64t, "s").unwrap();
    let null_test = fb.is_null(slot, "isn").unwrap();
    let notnull = fb.is_not_null(slot, "isnn").unwrap();
    let addr = fb.ptr_to_int(slot, i64t, "p2i").unwrap();
    let cond_sum = fb.and(null_test, notnull, "and2").unwrap();
    let picked = fb
        .select(cond_sum, masked, addr, "sel")
        .unwrap()
        .into_int_value();
    fb.ret(Some(&picked)).unwrap();

    assert_valid!(module);
}

#[test]
fn zero_of_covers_every_basic_type_variant() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();

    assert!(fb.zero_of(i64t.into()).is_int_value());
    assert!(fb.zero_of(ctx.f64_type().into()).is_float_value());
    assert!(fb
        .zero_of(ctx.ptr_type(AddressSpace::default()).into())
        .is_pointer_value());
    assert!(fb.zero_of(i64t.array_type(3).into()).is_array_value());
    assert!(fb
        .zero_of(ctx.struct_type(&[i64t.into()], false).into())
        .is_struct_value());
    assert!(fb.zero_of(i64t.vec_type(4).into()).is_vector_value());
}
