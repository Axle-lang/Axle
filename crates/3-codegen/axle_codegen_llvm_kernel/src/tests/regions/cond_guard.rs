//! [`CondGuard`] and [`GuardedEdge`] — the one-armed conditional and the edge
//! that decides which side of the branch holds the work.

use axle_common::IntBits;

use crate::builder::{IntCmp, OrderRel};
use crate::ir::Context;
use crate::regions::{CondGuard, CondGuardLabels, GuardedEdge};
use crate::tests::i64_fn_fixture;

/// The one-armed form emits two blocks, not three: no empty `else` sits in the
/// dump for a reader to account for.
#[test]
fn test_cond_guard_emits_no_else_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let slot = fb.alloca(i64t, "slot").expect("a slot");
    fb.store(slot, i64t.const_zero()).expect("init");
    let cond = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    let guard = CondGuard::open(
        &fb,
        cond,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: "work",
            join: "after",
        },
    )
    .expect("open");
    fb.store(slot, x).expect("the guarded write");
    guard.close(&fb).expect("close");

    let read = fb
        .load(i64t, slot, "read")
        .expect("the join reads the slot");
    fb.ret(Some(read.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert_eq!(
        f.block_count(),
        3,
        "entry, work and the join — and nothing else:\n{ir}"
    );
    assert!(
        ir.contains("br i1 %positive, label %work, label %after"),
        "the false edge goes straight to the join:\n{ir}"
    );
}

/// A guarded body that opened control flow of its own is branched from the
/// block it ends in — the same property `CondBranch` holds for its arms.
#[test]
fn test_cond_guard_closes_from_the_block_the_body_ends_in() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let cond = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    let guard = CondGuard::open(
        &fb,
        cond,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: "work",
            join: "after",
        },
    )
    .expect("open");

    let inner = fb.append_in(f, "inner");
    fb.br(inner).expect("the body branches on");
    fb.position(inner);
    guard.close(&fb).expect("close");
    fb.ret(Some(x.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("inner:") && ir.contains("br label %after"),
        "the block the body ends in reaches the join:\n{ir}"
    );
}

/// A body that terminated itself gets no branch: a second terminator is
/// invalid IR, and the join stays reachable through the false edge alone.
#[test]
fn test_cond_guard_leaves_a_self_terminated_body_alone() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let cond = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    let guard = CondGuard::open(
        &fb,
        cond,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: "work",
            join: "after",
        },
    )
    .expect("open");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the guarded body returns");
    guard.close(&fb).expect("close over a terminated body");
    fb.ret(Some(x.into())).expect("the join returns");

    assert_valid!(module);
}

/// The edge is a value the caller states, and it reaches the emitted `cond_br`
/// as the swapped pair.
///
/// A guard opened on the wrong edge produces IR that verifies and runs the
/// wrong body — the one failure in this module nothing downstream reports, so
/// it is asserted against the branch text rather than against `verify()`.
#[test]
fn test_guarded_edge_decides_which_side_of_the_branch_holds_the_work() {
    for (edge, expected) in [
        (
            GuardedEdge::WhenTrue,
            "br i1 %positive, label %work, label %after",
        ),
        (
            GuardedEdge::WhenFalse,
            "br i1 %positive, label %after, label %work",
        ),
    ] {
        let ctx = Context::new();
        let (module, builder, f) = i64_fn_fixture(&ctx);
        let fb = builder.ir();
        let i64t = ctx.types().int(IntBits::B64);
        let x = f
            .param(0)
            .expect("the fixture takes one i64")
            .as_int()
            .unwrap();

        let cond = fb
            .int_compare(
                IntCmp::signed(OrderRel::Gt),
                x,
                i64t.const_zero(),
                "positive",
            )
            .expect("the condition");
        let guard = CondGuard::open(
            &fb,
            cond,
            edge,
            CondGuardLabels {
                work: "work",
                join: "after",
            },
        )
        .expect("open");
        guard.close(&fb).expect("close");
        fb.ret(Some(x.into())).expect("the join returns");

        assert_valid!(module);
        let ir = module.ir_text();
        assert!(
            ir.contains(expected),
            "{edge:?} must emit `{expected}`:\n{ir}"
        );
    }
}
