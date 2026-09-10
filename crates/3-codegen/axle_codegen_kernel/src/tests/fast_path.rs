//! [`FastPath`] coverage — the preconditions it chains onto one fallback and
//! the φ its seal joins the two outcomes with.

use inkwell::context::Context;
use inkwell::types::BasicType;

use super::i64_fn_fixture;
use crate::builder::{IntCmp, OrderRel};
use crate::ir::FnBuilder;
use crate::regions::{FastPath, FastPathLabels};

fn labels() -> FastPathLabels<'static> {
    FastPathLabels {
        fallback: "slow",
        join: "done",
    }
}

/// The whole shape at two preconditions, verified by LLVM: both failures reach
/// the one fallback, the hot path reaches the join, and the φ has exactly the
/// two incomings the join has predecessors.
#[test]
fn test_fast_path_seals_a_verifiable_two_precondition_phi() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open in the entry block");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the first condition");
    path.require(&fb, positive, "hdr").expect("first guard");
    let small = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_int(64, false),
            "small",
        )
        .expect("the second condition, safe only past the first");
    path.require(&fb, small, "fast").expect("second guard");
    let doubled = fb.int_add(x, x, "doubled").expect("the hot work");

    let path = path
        .otherwise(&fb, Some(doubled.into()))
        .expect("otherwise");
    let joined = path
        .seal(
            &fb,
            i64t.as_basic_type_enum(),
            Some(i64t.const_zero().into()),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(&joined)).expect("the join returns the phi");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("br i1 %positive, label %hdr, label %slow")
            && ir.contains("br i1 %small, label %fast, label %slow"),
        "every failed precondition reaches the one fallback:\n{ir}"
    );
    assert!(
        ir.contains("phi i64 [ %doubled, %fast ], [ 0, %slow ]"),
        "the phi joins the hot path with the fallback, and nothing else:\n{ir}"
    );
}

/// The property a hand-rolled copy loses first: the hot path reaches the join
/// from the block it **ends** in, not from the block the last precondition
/// opened.
///
/// Naming the entry of the last step is the mistake, because that is the block
/// the caller has a variable for. LLVM then reports a φ whose incoming is not a
/// predecessor — malformed, with nothing at the guard to point at.
#[test]
fn test_fast_path_keys_the_phi_on_the_block_the_hot_path_ends_in() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    path.require(&fb, positive, "fast").expect("guard");

    let inner = fb.append_in(f, "fast.after");
    fb.br(inner).expect("the hot path branches on");
    fb.position(inner);
    let doubled = fb.int_add(x, x, "doubled").expect("the hot work");

    let joined = path
        .otherwise(&fb, Some(doubled.into()))
        .expect("otherwise")
        .seal(
            &fb,
            i64t.as_basic_type_enum(),
            Some(i64t.const_zero().into()),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(&joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("%fast.after ]"),
        "the phi's hot incoming is the block the path ends in:\n{ir}"
    );
    assert!(
        !ir.contains("%fast ]"),
        "the block the path started in is not a predecessor of the join:\n{ir}"
    );
}

/// A hot path that returned reaches the join through no block, so it owes no φ
/// incoming and gets no branch — a copy that emitted one anyway would leave the
/// block with two terminators.
#[test]
fn test_fast_path_gives_a_self_terminated_hot_path_no_phi_incoming() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    path.require(&fb, positive, "fast").expect("guard");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the hot path returns");

    let joined = path
        .otherwise(&fb, Some(x.into()))
        .expect("otherwise, over a terminated path")
        .seal(&fb, i64t.as_basic_type_enum(), Some(x.into()), "answer")
        .expect("seal");
    fb.ret(Some(&joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        !ir.contains("%fast ]"),
        "a hot path that returned is not a predecessor of the join:\n{ir}"
    );
}

/// The dump reads in the order control takes it — every hot step, then the
/// fallback, then the join.
///
/// The fallback has to be appended before the first test can branch to it, so
/// without the sink at the close the listing would open on the cold block and
/// read backwards. That is invisible to `verify()` and to every assertion about
/// the CFG, which is why it is asserted on the block order itself.
#[test]
fn test_fast_path_lays_the_fallback_and_join_behind_the_hot_blocks() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the first condition");
    path.require(&fb, positive, "hdr").expect("first guard");
    let small = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_int(64, false),
            "small",
        )
        .expect("the second condition");
    path.require(&fb, small, "fast").expect("second guard");

    path.otherwise(&fb, Some(x.into()))
        .expect("otherwise")
        .seal(
            &fb,
            i64t.as_basic_type_enum(),
            Some(i64t.const_zero().into()),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(&i64t.const_zero())).expect("the join returns");

    assert_valid!(module);
    let order: Vec<String> = f
        .get_basic_blocks()
        .iter()
        .map(|bb| bb.get_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        order,
        vec!["entry", "hdr", "fast", "slow", "done"],
        "the listing follows control, not the order the blocks had to be minted in"
    );
}

/// The path that answers nothing: no φ, and the builder lands at the join so
/// the work after the region emits there.
#[test]
fn test_fast_path_close_emits_no_phi_and_lands_at_the_join() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let slot = fb
        .alloca(i64t.as_basic_type_enum(), "slot")
        .expect("a slot");
    fb.store(slot, i64t.const_zero()).expect("init");
    let path = FastPath::open(&fb, labels()).expect("open");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    path.require(&fb, positive, "fast").expect("guard");
    fb.store(slot, x).expect("the guarded write");
    path.otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");

    let read = fb
        .load(i64t.as_basic_type_enum(), slot, "read")
        .expect("the join reads the slot");
    fb.ret(Some(&read)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        !ir.contains(" phi "),
        "a valueless region owes no phi:\n{ir}"
    );
}

/// The guard hands its branch back rather than weighting it: an exhausted arena
/// chunk and a null string argument are both cold, and the kernel cannot tell
/// which — nor that either is.
#[test]
fn test_fast_path_hands_back_each_branch_it_emitted() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    let branch = path.require(&fb, positive, "fast").expect("guard");
    assert!(
        branch.is_conditional().expect("the guard emits a branch"),
        "the handed-back instruction is the conditional one a profile attaches to"
    );
    path.otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");
    fb.ret(Some(&x)).expect("the join returns");
    assert_valid!(module);
}

/// A region whose two paths disagree about producing a value is refused, not
/// built.
///
/// The φ would have one incoming against two predecessors — valid to construct,
/// rejected by `verify()` far from the path that skipped its value.
#[test]
fn test_fast_path_seal_refuses_paths_that_disagree_about_a_value() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    path.require(&fb, positive, "fast").expect("guard");
    path.otherwise(&fb, None)
        .expect("otherwise, with no value")
        .seal(&fb, i64t.as_basic_type_enum(), Some(x.into()), "answer")
        .expect_err("a fallback value with no hot value is not a phi");
}

/// No precondition at all is the degenerate case, and it must stay well-formed:
/// the fallback is unreachable, and LLVM accepts that rather than the caller
/// having to special-case it.
#[test]
fn test_fast_path_with_no_precondition_leaves_an_unreachable_fallback() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let path = FastPath::open(&fb, labels()).expect("open");
    path.otherwise(&fb, Some(x.into()))
        .expect("otherwise")
        .seal(
            &fb,
            i64t.as_basic_type_enum(),
            Some(i64t.const_zero().into()),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(&i64t.const_zero())).expect("the join returns");

    assert_valid!(module);
}
