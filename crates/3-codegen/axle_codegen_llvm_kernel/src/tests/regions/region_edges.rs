//! Edge cases of the guard chain, the diamond φ, the counted loop and the tag
//! switch, asserted on the printed IR.
//!
//! `verify()` accepts a φ whose incomings are swapped, a loop that counts by
//! two, and a switch whose default is the wrong block. Each assertion here
//! reads the text that such a mistake would change.

use axle_common::IntBits;

use crate::builder::IntCmp;
use crate::compare::Signedness;
use crate::ir::{Addr, Context, Value};
use crate::regions::diamond::{BranchOutcome, Diamond};
use crate::regions::{
    CountedLoop, CountedLoopLabels, GuardChain, GuardChainLabels, TagSwitch, TagSwitchLabels,
};
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

fn test_label(index: usize) -> String {
    format!("test{index}")
}

fn chain_labels() -> GuardChainLabels<'static> {
    GuardChainLabels {
        hit: "hit",
        miss: "miss",
        join: "join",
        test: test_label,
    }
}

fn counted_labels() -> CountedLoopLabels<'static> {
    CountedLoopLabels {
        header: "loop.head",
        body: "loop.body",
        latch: "loop.cont",
        exit: "loop.exit",
        iv: "i",
        compare: "in.range",
        next: "i.next",
    }
}

fn tag_labels() -> TagSwitchLabels<'static> {
    TagSwitchLabels {
        case: "case",
        cont: "cont",
    }
}

/// A one-test chain over `is_nonzero`, sealed with the given predicates and
/// widened back to `i64` so the function returns. Returns the printed IR.
fn sealed_chain_text(matched_on_hit: bool, unmatched_on_miss: bool) -> String {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let is_nonzero = fb
        .int_compare(IntCmp::Ne, x, i64t.const_zero(), "is_nonzero")
        .expect("the predicate");
    let mut chain = GuardChain::open(&fb, chain_labels()).expect("open the chain");
    chain.test(&fb, is_nonzero, 1).expect("the first link");
    let folded = chain
        .seal(
            &fb,
            fb.const_bool(matched_on_hit),
            fb.const_bool(unmatched_on_miss),
            "folded",
        )
        .expect("seal the chain");
    let widened = fb
        .int_z_extend(folded.as_int(), i64t, "widened")
        .expect("widen the predicate");
    fb.ret(Some(widened.into())).expect("the join returns");
    module.ir_text()
}

/// The φ names the hit block with the matched predicate and the miss block with
/// the unmatched one. Swapping the two gives a predicate true on the wrong path,
/// and `verify()` accepts that.
#[test]
fn test_guard_chain_seal_joins_the_hit_edge_and_the_miss_edge_in_that_order() {
    let ir = sealed_chain_text(true, false);

    assert!(
        ir.contains("%folded = phi i1 [ true, %hit ], [ false, %miss ]"),
        "the hit edge carries the matched predicate and the miss edge the unmatched one:\n{ir}"
    );
}

/// The last failing test falls through to `miss`, so a `br` to that block must
/// be emitted from the test block the chain ended in.
#[test]
fn test_guard_chain_routes_the_last_failure_to_the_miss_block() {
    let ir = sealed_chain_text(true, false);

    assert!(
        ir.contains("br label %miss"),
        "the last failing test must branch to the miss block:\n{ir}"
    );
}

/// With no test at all the entry is the only failing block, so it must branch
/// to `miss` on its own.
#[test]
fn test_guard_chain_with_no_test_sends_the_entry_to_the_miss_block() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let chain = GuardChain::open(&fb, chain_labels()).expect("open the chain");
    let folded = chain
        .seal(&fb, fb.const_bool(true), fb.const_bool(false), "folded")
        .expect("seal with no test");
    let widened = fb
        .int_z_extend(folded.as_int(), i64t, "widened")
        .expect("widen the predicate");
    fb.ret(Some(widened.into())).expect("the join returns");

    assert_valid!(module);
    assert!(
        module.ir_text().contains("br label %miss"),
        "with no test the entry itself must reach the miss block"
    );
}

/// When the hit and miss outcomes are the same constant, the join has one
/// answer and no φ is needed. A φ with two identical incomings would be valid
/// IR that a reader cannot tell from a real merge.
#[test]
fn test_guard_chain_with_identical_outcomes_answers_the_bare_predicate() {
    let ir = sealed_chain_text(true, true);

    assert!(
        !ir.contains("phi "),
        "identical outcomes must not produce a phi:\n{ir}"
    );
}

/// A diamond whose then arm returns has one incoming, and that incoming must
/// name the else block, the only arm that reaches the merge.
#[test]
fn test_diamond_with_one_live_arm_names_that_arm_as_the_only_incoming() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let param = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, param, i64t.const_zero(), "c")
        .unwrap();
    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge_bb = fb.append("merge").unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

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
    assert!(
        module.ir_text().contains("%phi = phi i64 [ 20, %else ]"),
        "the single incoming must be the else value from the else block"
    );
}

/// Both arms reach the merge: each value must be paired with the block of its
/// own arm, in the order the arms were given.
#[test]
fn test_diamond_with_both_arms_live_pairs_each_value_with_its_own_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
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
    assert!(
        module
            .ir_text()
            .contains("%phi = phi i64 [ 10, %then ], [ 20, %else ]"),
        "each arm's value must be keyed on that arm's block"
    );
}

/// The printed IR of one counted walk over `0..bound`, with an empty body.
fn counted_walk_text() -> String {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let bound = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let slot = Addr::assume(
        fb.alloca_in_entry(i64t, "i.slot").expect("a counter slot"),
        i64t,
    );
    let walk = CountedLoop::open(&fb, slot, bound, Signedness::Unsigned, counted_labels())
        .expect("open the loop");
    walk.close(&fb).expect("close the loop");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the exit returns");
    module.ir_text()
}

/// The counter starts at zero. A walk that started at one would skip its first
/// element and still verify.
#[test]
fn test_counted_loop_zeroes_its_counter_before_the_header() {
    let ir = counted_walk_text();

    assert!(
        ir.contains("store i64 0, ptr %i.slot"),
        "the counter slot must be initialised to zero:\n{ir}"
    );
}

/// The header enters the body when `iv < bound` holds and leaves otherwise.
/// Swapping the two targets runs the body for an exhausted count.
#[test]
fn test_counted_loop_header_enters_the_body_when_the_compare_holds() {
    let ir = counted_walk_text();

    assert!(
        ir.contains("br i1 %in.range, label %loop.body, label %loop.exit"),
        "a true compare must enter the body:\n{ir}"
    );
}

/// The latch adds exactly one to the counter. A step of two visits half the
/// elements and verifies.
#[test]
fn test_counted_loop_latch_steps_the_counter_by_one() {
    let ir = counted_walk_text();

    assert!(
        ir.contains("%i.next = add i64 %i, 1"),
        "the induction variable must advance by one:\n{ir}"
    );
}

/// An arm opened by name does not consume a positional index, but it is still
/// a case, so the next positional arm is `case.1` and not `case.0`.
#[test]
fn test_tag_switch_positional_arm_after_a_named_one_takes_the_next_index() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let tag = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let default_bb = fb.append_in(f, "default");
    let mut sw = TagSwitch::open(&fb, tag, tag_labels()).expect("open");
    sw.arm_named(&fb, i64t.const_bits(5, SignFill::Zeroed), "special")
        .expect("a named arm");
    sw.arm(&fb, i64t.const_bits(6, SignFill::Zeroed))
        .expect("a positional arm");
    sw.close(&fb, default_bb).expect("close");

    let ir = module.ir_text();
    assert!(
        ir.contains("special:"),
        "the named arm keeps its name:\n{ir}"
    );
    assert!(
        ir.contains("case.1:"),
        "the positional arm counts the arm before it:\n{ir}"
    );
    assert!(
        !ir.contains("case.0:"),
        "no positional arm may take index zero after a named one:\n{ir}"
    );
}

/// Closing the switch leaves the builder in the continuation, which is where
/// the code after the switch is emitted.
#[test]
fn test_tag_switch_close_leaves_the_builder_at_the_continuation() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let tag = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let default_bb = fb.append_in(f, "default");
    let mut sw = TagSwitch::open(&fb, tag, tag_labels()).expect("open");
    sw.arm(&fb, i64t.const_zero()).expect("arm");
    let cont = sw.cont();
    sw.close(&fb, default_bb).expect("close");

    assert_eq!(
        fb.insert_block(),
        Some(cont),
        "the builder must sit in the continuation after the switch"
    );
}

/// The default block is the caller's, and it is the target the `switch` names
/// when no tag matches.
#[test]
fn test_tag_switch_names_the_caller_default_in_the_switch() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let tag = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let default_bb = fb.append_in(f, "default");
    let mut sw = TagSwitch::open(&fb, tag, tag_labels()).expect("open");
    sw.arm(&fb, i64t.const_zero()).expect("arm");
    sw.close(&fb, default_bb).expect("close");

    assert!(
        module.ir_text().contains("label %default ["),
        "the switch must name the caller's default as its else target"
    );
}
