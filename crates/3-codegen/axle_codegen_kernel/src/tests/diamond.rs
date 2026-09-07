//! [`Diamond::seal`] live-shape coverage — all four shapes plus the
//! shape-error path — and [`NullGuard`]'s geometry.

use super::i64_fn_fixture;
use crate::{Addr, Diamond, FnBuilder, IrError, NullGuard, NullGuardLabels};
use inkwell::context::Context;
use inkwell::AddressSpace;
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
    assert!(matches!(r, Err(IrError::Shape { .. })));
}

/// The `require_exit` guard is reached from three distinct arms of the
/// live-shape match, and each arm calls it on its own operand. A test of one
/// arm proves nothing about the others: the else-only arm, and each side of
/// the both-live arm, need their own refusal.
#[test]
fn diamond_else_only_value_without_exit_block_is_a_shape_error() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let v = i64t.const_int(1, false);

    // Mirror of the then-only shape: the `(None, Some(v))` arm reads `els.1`,
    // and an arm that read `then.1` by copy-paste would report success here.
    let r = Diamond::seal(
        &fb,
        i64t.into(),
        (None, None),
        (Some(v.into()), None),
        "phi",
    );
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "diamond branch produced a value without a live exit block",
            ..
        })
    ));
}

#[test]
fn diamond_both_live_then_without_exit_block_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let else_bb = fb.append("else").unwrap();

    // Both arms live, but `then` hands no exit block. The guard runs before
    // the identical-value short-circuit, so it must fire even here.
    let r = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(i64t.const_int(1, false).into()), None),
        (Some(i64t.const_int(2, false).into()), Some(else_bb)),
        "phi",
    );
    assert!(matches!(r, Err(IrError::Shape { .. })));
}

#[test]
fn diamond_both_live_else_without_exit_block_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let then_bb = fb.append("then").unwrap();

    // The other side of the both-live arm: `then` is complete and `else` is
    // not. Checking only `then.1` would let this reach `phi` with a bad edge.
    let r = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(i64t.const_int(1, false).into()), Some(then_bb)),
        (Some(i64t.const_int(2, false).into()), None),
        "phi",
    );
    assert!(matches!(r, Err(IrError::Shape { .. })));
}

#[test]
fn diamond_both_live_identical_value_still_requires_both_exits() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let v = i64t.const_int(7, false);

    // The `tv == ev` short-circuit sits *after* the exit checks. Hoisting it
    // above them would silently accept a caller that lost track of a branch's
    // exit block — the very bug the guard exists to name.
    let r = Diamond::seal(
        &fb,
        i64t.into(),
        (Some(v.into()), None),
        (Some(v.into()), None),
        "phi",
    );
    assert!(matches!(r, Err(IrError::Shape { .. })));
}

#[test]
fn diamond_both_dead_returns_a_zero_of_the_requested_type() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let f64t = ctx.f64_type();

    // The unreachable-merge arm must type its filler off `ty`, not off a
    // hard-wired int: the caller's slot is whatever type the diamond declared.
    let out = Diamond::seal(&fb, f64t.into(), (None, None), (None, None), "phi").unwrap();

    assert!(
        out.is_float_value(),
        "the dead-merge filler must match the requested type"
    );
    assert!(fb.is_terminated(), "the dead merge must be capped");
    assert_valid!(module);
}

/// The guard hands its branch back rather than annotating it: which side of a
/// null test is hot is a judgement about the program, and the caller is the one
/// holding it.
#[test]
fn null_guard_hands_back_the_branch_it_emitted() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty.into()), "p")
        .unwrap()
        .into_pointer_value();

    let guard = NullGuard::open(
        &fb,
        ptr,
        NullGuardLabels {
            test: "isnull",
            work: "work",
            join: "join",
        },
    )
    .unwrap();
    assert!(
        guard.branch().is_conditional().unwrap(),
        "the guard's branch is the conditional one a profile attaches to"
    );
    guard.close(&fb).unwrap();
    fb.ret(Some(&ctx.i64_type().const_zero())).unwrap();

    assert_valid!(module);
}

/// The shape `?.` lowers to: a slot pre-set to the answer for null, written
/// again under the guard, and read once at the join. The null path costs no
/// block of its own — the guard branches straight there — so the function holds
/// entry, work and join and nothing else.
#[test]
fn null_guard_join_reads_the_slot_both_paths_left_written() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty.into()), "p")
        .unwrap()
        .into_pointer_value();

    let slot = Addr::assume(fb.alloca_in_entry(i64t, "slot").unwrap(), i64t.into());
    fb.store_at(slot, i64t.const_zero()).unwrap();

    let guard = NullGuard::open(
        &fb,
        ptr,
        NullGuardLabels {
            test: "isnull",
            work: "work",
            join: "join",
        },
    )
    .unwrap();
    fb.store_at(slot, i64t.const_int(42, false)).unwrap();
    guard.close(&fb).unwrap();

    let merged = fb.load_at(slot, "val").unwrap();
    fb.ret(Some(&merged)).unwrap();

    assert_eq!(
        f.count_basic_blocks(),
        3,
        "entry, work and join — the null path branches to the join directly"
    );
    assert_valid!(module);
}

/// The value-producing close: the φ joins the guarded answer with the value
/// the skipped path stands for, and neither incoming block came from the
/// caller.
///
/// This is the refcount decrement's shape — "did this drop the last
/// reference?" is `false` on a null pointer — and the null incoming is the
/// block the region opened from, which has no name at any call site.
#[test]
fn null_guard_seal_joins_the_work_answer_with_the_skip_value() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty.into()), "p")
        .unwrap()
        .into_pointer_value();

    let guard = NullGuard::open(
        &fb,
        ptr,
        NullGuardLabels {
            test: "isnull",
            work: "work",
            join: "join",
        },
    )
    .unwrap();
    let answer = fb.int_add(i64t.const_int(1, false), i64t.const_int(2, false), "sum");
    let answer = answer.unwrap();
    let merged = guard
        .seal(
            &fb,
            i64t.into(),
            answer.into(),
            i64t.const_zero().into(),
            "answer",
        )
        .unwrap();
    fb.ret(Some(&merged)).unwrap();

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(ir.contains("phi i64"), "the seal owes a phi:\n{ir}");
    assert!(
        ir.contains("%work ]") && ir.contains("%entry ]"),
        "the two incomings are the work exit and the block the region opened \
         from — the null edge has no block of its own:\n{ir}"
    );
}

/// A guarded body that opened control flow of its own reaches the φ from the
/// block it **ends** in. Naming `work` there would be a φ incoming that is not
/// a predecessor — the failure the region exists to make unwritable.
#[test]
fn null_guard_seal_keys_the_phi_on_the_block_the_body_ends_in() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty.into()), "p")
        .unwrap()
        .into_pointer_value();

    let guard = NullGuard::open(
        &fb,
        ptr,
        NullGuardLabels {
            test: "isnull",
            work: "work",
            join: "join",
        },
    )
    .unwrap();
    // The body's own continuation, standing in for the underflow guard the
    // refcount decrement emits between `open` and the seal.
    let after = fb.append_in(f, "work.after");
    fb.br(after).unwrap();
    fb.position(after);
    let answer = fb.int_add(i64t.const_int(1, false), i64t.const_int(2, false), "sum");
    let merged = guard
        .seal(
            &fb,
            i64t.into(),
            answer.unwrap().into(),
            i64t.const_zero().into(),
            "answer",
        )
        .unwrap();
    fb.ret(Some(&merged)).unwrap();

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("%work.after ]"),
        "the phi's work incoming is the block the body ends in:\n{ir}"
    );
    assert!(
        !ir.contains("%work ]"),
        "the block the body started in is no longer a predecessor:\n{ir}"
    );
}

/// A guarded body that returned reaches the join through no block, so the φ
/// mirrors the skip value alone rather than claiming an incoming it has no
/// edge for.
#[test]
fn null_guard_seal_over_a_self_terminated_body_keeps_only_the_skip_value() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty.into()), "p")
        .unwrap()
        .into_pointer_value();

    let guard = NullGuard::open(
        &fb,
        ptr,
        NullGuardLabels {
            test: "isnull",
            work: "work",
            join: "join",
        },
    )
    .unwrap();
    fb.ret(Some(&i64t.const_int(7, false))).unwrap();
    let merged = guard
        .seal(
            &fb,
            i64t.into(),
            i64t.const_int(9, false).into(),
            i64t.const_zero().into(),
            "answer",
        )
        .unwrap();
    fb.ret(Some(&merged)).unwrap();

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        !ir.contains("%work ]"),
        "a body that returned is not a predecessor of the join:\n{ir}"
    );
}
