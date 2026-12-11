//! [`FnBuilder::guard_split`](crate::ir::FnBuilder::guard_split) coverage — the
//! abort/ok pair it emits and the folded shapes it answers `None` for.

use axle_common::IntBits;

use crate::bounds::SplitLabels;
use crate::builder::{IntCmp, OrderRel};
use crate::ir::{Cond, Context};
use crate::tests::{i64_fn_fixture, is_conditional_branch};
use crate::widths::SignFill;

fn labels() -> SplitLabels<'static> {
    SplitLabels {
        abort_block: "guard.abort",
        ok_block: "guard.ok",
    }
}

/// The shape: the abort path is entered first and terminated by the caller,
/// then the ok path continues where the caller left off. Verified by LLVM.
#[test]
fn test_guard_split_emits_a_verifiable_abort_and_ok_path() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let bad = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_zero(),
            "negative",
        )
        .expect("the guard condition");
    let split = fb
        .guard_split(bad, &labels())
        .expect("open")
        .expect("a runtime condition does not fold");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the abort path returns");
    fb.resume_after_guard(split);
    fb.ret(Some(x.into())).expect("the ok path returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("br i1 %negative, label %guard.abort, label %guard.ok"),
        "the true edge is the abort one:\n{ir}"
    );
}

/// A guard that provably never trips is folded away rather than emitted.
///
/// Emitting it would cost two blocks, a branch and an abort on a path no
/// execution takes — and it would split the block the caller was mid-way
/// through, which is the part that is not free.
#[test]
fn test_guard_split_folds_a_constant_false_condition() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let never = ctx.types().bool().const_zero();
    let folded = fb
        .guard_split(Cond::assume(never), &labels())
        .expect("open");

    assert!(folded.is_none(), "a guard that cannot trip guards nothing");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the caller returns");
    assert_eq!(f.block_count(), 1, "the caller's block was not split");
    assert_valid!(module);
}

/// A guard that always trips is **not** folded: that is a caller computing a
/// condition it did not mean, and it belongs in the IR where it can be seen
/// rather than quietly reshaped into a straight line.
#[test]
fn test_guard_split_keeps_a_constant_true_condition() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let always = ctx.types().bool().const_bits(1, SignFill::Zeroed);
    let split = fb
        .guard_split(Cond::assume(always), &labels())
        .expect("open")
        .expect("a constant true is emitted, not folded");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the abort path returns");
    fb.resume_after_guard(split);
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the ok path returns");

    assert_valid!(module);
    assert_eq!(
        f.block_count(),
        3,
        "entry, abort and ok — the split was emitted"
    );
}

/// `resume_after_guard` hands back the branch it emitted, because how cold an
/// abort path is, is a judgement about the program the kernel has no view on.
#[test]
fn test_resume_after_guard_hands_back_the_branch() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let bad = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_zero(),
            "negative",
        )
        .expect("the guard condition");
    let split = fb
        .guard_split(bad, &labels())
        .expect("open")
        .expect("a runtime condition does not fold");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the abort path returns");

    let branch = fb.resume_after_guard(split);
    assert!(
        is_conditional_branch(branch),
        "the handed-back instruction is the one a weight profile attaches to"
    );
    fb.ret(Some(x.into())).expect("the ok path returns");
    assert_valid!(module);
}

/// Splitting a block that already ends is refused: a second terminator is
/// invalid IR, and the refusal names the op rather than letting `verify()`
/// report it somewhere else.
#[test]
fn test_guard_split_refuses_a_terminated_block() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let bad = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_zero(),
            "negative",
        )
        .expect("the guard condition");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the caller terminates first");

    assert!(
        fb.guard_split(bad, &labels()).is_err(),
        "a block that already ends cannot be split"
    );
}
