//! [`Diamond::seal`] live-shape coverage — all four shapes plus the
//! shape-error path.

use super::i64_fn_fixture;
use crate::{Diamond, FnBuilder, IrError};
use inkwell::context::Context;
use inkwell::IntPredicate;

#[test]
fn diamond_both_branches_live_seals_a_two_incoming_phi() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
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
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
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
fn diamond_only_else_live_seals_a_single_incoming_phi() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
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
fn diamond_only_then_live_seals_a_single_incoming_phi() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let param = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(IntPredicate::NE, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // Mirror of the else-live shape: `else` returns early, `then` flows.
    fb.position(then_bb);
    let tv = i64t.const_int(10, false);
    fb.br(merge_bb).unwrap();
    fb.position(else_bb);
    fb.ret(Some(&i64t.const_int(2, false))).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(tv.into()), Some(then_bb)),
        (None, None),
        "phi",
    )
    .unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_both_dead_caps_merge_with_unreachable() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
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
