//! [`Diamond::seal`] live-shape coverage — all four shapes plus the
//! shape-error path.

use axle_common::IntBits;

use super::i64_fn_fixture;
use crate::builder::IntCmp;
use crate::diamond::{BranchOutcome, Diamond};
use crate::ir::{Context, IrError, Value};
use crate::types::FloatBits;
use crate::widths::SignFill;

#[test]
fn diamond_both_branches_live_seals_a_two_incoming_phi() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let param = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    fb.position(then_bb);
    let tv = i64t.const_bits(10, SignFill::Zeroed);
    fb.br(merge_bb).unwrap();
    fb.position(else_bb);
    let ev = i64t.const_bits(20, SignFill::Zeroed);
    fb.br(merge_bb).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        BranchOutcome::Reached {
            block: then_bb,
            value: Some(tv.into()),
        },
        BranchOutcome::Reached {
            block: else_bb,
            value: Some(ev.into()),
        },
        "phi",
    )
    .unwrap();
    fb.ret(Some(out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_both_live_identical_value_skips_the_phi() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let param = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // The same SSA value flows out of both arms (a constant is uniqued),
    // so seal must return the bare value and emit no φ.
    let v = i64t.const_bits(7, SignFill::Zeroed);
    fb.position(then_bb);
    fb.br(merge_bb).unwrap();
    fb.position(else_bb);
    fb.br(merge_bb).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        BranchOutcome::Reached {
            block: then_bb,
            value: Some(v.into()),
        },
        BranchOutcome::Reached {
            block: else_bb,
            value: Some(v.into()),
        },
        "phi",
    )
    .unwrap();
    assert_eq!(
        out,
        v.into(),
        "identical-value diamond must return the bare value"
    );
    fb.ret(Some(out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_only_else_live_seals_a_single_incoming_phi() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let param = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // `then` returns early (dead at the merge); only `else` reaches it.
    fb.position(then_bb);
    fb.ret(Some(i64t.const_bits(1, SignFill::Zeroed).into()))
        .unwrap();
    fb.position(else_bb);
    let ev = i64t.const_bits(20, SignFill::Zeroed);
    fb.br(merge_bb).unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        BranchOutcome::Dead,
        BranchOutcome::Reached {
            block: else_bb,
            value: Some(ev.into()),
        },
        "phi",
    )
    .unwrap();
    fb.ret(Some(out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_only_then_live_seals_a_single_incoming_phi() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let param = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // Mirror of the else-live shape: `else` returns early, `then` flows.
    fb.position(then_bb);
    let tv = i64t.const_bits(10, SignFill::Zeroed);
    fb.br(merge_bb).unwrap();
    fb.position(else_bb);
    fb.ret(Some(i64t.const_bits(2, SignFill::Zeroed).into()))
        .unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        BranchOutcome::Reached {
            block: then_bb,
            value: Some(tv.into()),
        },
        BranchOutcome::Dead,
        "phi",
    )
    .unwrap();
    fb.ret(Some(out)).unwrap();

    assert_valid!(module);
}

#[test]
fn diamond_both_dead_caps_merge_with_unreachable() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let param = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    // Both arms return early — the merge is unreachable.
    fb.position(then_bb);
    fb.ret(Some(i64t.const_bits(1, SignFill::Zeroed).into()))
        .unwrap();
    fb.position(else_bb);
    fb.ret(Some(i64t.const_bits(2, SignFill::Zeroed).into()))
        .unwrap();

    fb.position(merge_bb);
    let out = Diamond::seal(
        &fb,
        i64t.into(),
        BranchOutcome::Dead,
        BranchOutcome::Dead,
        "phi",
    )
    .unwrap();
    // seal returns a typed zero and caps the block with `unreachable`; the
    // value is unused but must be well-typed so the caller's slot is valid.
    assert!(out.as_int().is_some());

    assert_valid!(module);
}

/// The two malformed shapes, each refused where it becomes wrong.
///
/// A value whose block is gone describes no arm at all, so the constructor
/// refuses it and `Diamond::seal` cannot be handed one. An arm that rejoined
/// with no value is only wrong for a close that answers something, so that one
/// is the seal's. The four tests this replaces each drove one arm of the seal's
/// match to the same guard; there is one path to each now.
#[test]
fn branch_outcome_refuses_a_value_whose_block_is_gone() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let v = i64t.const_bits(1, SignFill::Zeroed);
    let join = fb.append_in(f, "join");
    fb.position(join);

    assert!(matches!(
        BranchOutcome::read(Some(v.into()), None),
        Err(IrError::Shape {
            invariant: "diamond arm produced a value without a live exit block",
            ..
        })
    ));
    // The other half is not the constructor's: an arm may rejoin without a
    // value when the region only closes, so it is `seal` — the close that
    // *answers* something — that refuses it.
    let reached_empty =
        BranchOutcome::read(None, Some(join)).expect("rejoining with no value is a shape");
    assert!(matches!(
        Diamond::seal(&fb, i64t.into(), reached_empty, BranchOutcome::Dead, "phi"),
        Err(IrError::Shape {
            invariant: "diamond arm reached the merge with no value for the phi",
            ..
        })
    ));
}

/// And the two that do describe one are read back as themselves.
#[test]
fn branch_outcome_reads_a_live_arm_and_a_dead_one() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let v = i64t.const_bits(1, SignFill::Zeroed);
    let block = fb.append_in(f, "b");

    assert!(matches!(
        BranchOutcome::read(Some(v.into()), Some(block)),
        Ok(BranchOutcome::Reached { value: Some(_), .. })
    ));
    assert!(matches!(
        BranchOutcome::read(None, None),
        Ok(BranchOutcome::Dead)
    ));
}

#[test]
fn diamond_both_dead_returns_a_zero_of_the_requested_type() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let f64t = ctx.types().float(FloatBits::B64);

    // The unreachable-merge arm must type its filler off `ty`, not off a
    // hard-wired int: the caller's slot is whatever type the diamond declared.
    let out = Diamond::seal(
        &fb,
        f64t.into(),
        BranchOutcome::Dead,
        BranchOutcome::Dead,
        "phi",
    )
    .unwrap();

    assert!(
        out.as_float().is_some(),
        "the dead-merge filler must match the requested type"
    );
    assert!(fb.is_terminated(), "the dead merge must be capped");
    assert_valid!(module);
}
