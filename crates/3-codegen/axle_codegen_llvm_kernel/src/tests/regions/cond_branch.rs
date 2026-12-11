//! [`CondBranch`], [`CondGuard`] and [`NullGuard`] — the two-way branch on a
//! condition and its one-armed forms.
//!
//! The properties here are the ones invisible in the source of a hand-rolled
//! copy: the φ is keyed on each arm's **exit** block rather than its entry, an
//! arm that terminated itself contributes no incoming instead of a wrong one,
//! and a guard opened on the wrong edge runs the wrong body. The first two are
//! reported by `verify()` far from the site that caused them and the third is
//! not reported at all, which is the argument for the engine.

use axle_common::IntBits;

use crate::builder::{IntCmp, OrderRel};
use crate::ir::Context;
use crate::regions::{CondBranch, CondBranchLabels};
use crate::tests::{i64_fn_fixture, opcode_of};

fn labels() -> CondBranchLabels<'static> {
    CondBranchLabels {
        then: "yes",
        els: "no",
        join: "join",
    }
}

/// The whole shape, verified by LLVM: two arms, a φ, a reachable join.
#[test]
fn test_cond_branch_seals_a_verifiable_two_way_phi() {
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
    let br = CondBranch::open(&fb, cond, labels()).expect("open in the entry block");
    let doubled = fb.int_add(x, x, "doubled").expect("the then arm's work");
    let br = br.otherwise(&fb, Some(doubled.into())).expect("otherwise");
    let negated = fb.int_sub(i64t.const_zero(), x, "neg").expect("else work");
    let joined = br
        .seal(&fb, i64t.into(), Some(negated.into()), "answer")
        .expect("seal");

    fb.ret(Some(joined)).expect("the join returns the phi");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("phi i64"), "a phi must be emitted:\n{ir}");
    assert!(
        ir.contains("yes:") && ir.contains("no:") && ir.contains("join:"),
        "each block keeps the label the caller named:\n{ir}"
    );
}

/// The property a hand-rolled copy loses first: an arm that opens control flow
/// of its own reaches the join from the block it **ends** in.
///
/// Naming the arm's entry block in the φ is the mistake, because the entry is
/// the block the caller has a variable for. LLVM then reports a φ whose
/// incoming block is not a predecessor — a malformed function, with nothing at
/// the arm to point at.
#[test]
fn test_cond_branch_keys_the_phi_on_the_block_an_arm_ends_in() {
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
    let br = CondBranch::open(&fb, cond, labels()).expect("open");

    // The then arm's own two-way branch: it ends in `inner.merge`, not `yes`.
    let inner_then = fb.append_in(f, "inner.then");
    let inner_merge = fb.append_in(f, "inner.merge");
    fb.cond_br(cond, inner_then, inner_merge)
        .expect("the arm's own guard");
    fb.position(inner_then);
    fb.br(inner_merge).expect("the guarded side rejoins");
    fb.position(inner_merge);
    let inner = fb.int_add(x, x, "inner.value").expect("the arm's value");

    let br = br.otherwise(&fb, Some(inner.into())).expect("otherwise");
    let joined = br
        .seal(&fb, i64t.into(), Some(x.into()), "answer")
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("%inner.merge ]"),
        "the phi's incoming block is the one the arm ends in:\n{ir}"
    );
    assert!(
        !ir.contains("%yes ]"),
        "the arm's entry block is not a predecessor of the join:\n{ir}"
    );
}

/// An arm that returned reaches the join through no block, so it owes no φ
/// incoming. A copy that branched it anyway would emit a second terminator.
#[test]
fn test_cond_branch_gives_a_self_terminated_arm_no_phi_incoming() {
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
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the then arm returns");
    let br = br
        .otherwise(&fb, Some(x.into()))
        .expect("otherwise, over a terminated arm");
    let joined = br
        .seal(&fb, i64t.into(), Some(x.into()), "answer")
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        !ir.contains("%yes ]"),
        "an arm that returned is not a predecessor of the join:\n{ir}"
    );
}

/// Both arms dead: the join is unreachable, and `Diamond::seal` caps it rather
/// than leaving a block with no terminator.
#[test]
fn test_cond_branch_with_both_arms_terminated_caps_the_join() {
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
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the then arm returns");
    let br = br.otherwise(&fb, None).expect("otherwise");
    fb.ret(Some(x.into())).expect("the else arm returns");
    br.seal(&fb, i64t.into(), Some(x.into()), "answer")
        .expect("seal caps the unreachable join");

    assert_valid!(module);
}

/// The `cond_br` is handed back so a caller with a branch-weight profile can
/// annotate it — the kernel has no view on which side is hot.
#[test]
fn test_cond_branch_hands_back_the_branch_it_emitted() {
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
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    let emitted = br.branch();
    assert_eq!(
        opcode_of(emitted),
        "br",
        "the handed-back instruction is the region's own branch"
    );
    br.otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");
    fb.ret(Some(x.into())).expect("the join returns");
    assert_valid!(module);
}

/// A region whose arms disagree about producing a value is refused, not built.
///
/// The φ would have one incoming and the join two predecessors — valid to
/// construct, rejected by `verify()` far from the arm that skipped its value.
#[test]
fn test_cond_branch_seal_refuses_arms_that_disagree_about_a_value() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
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
    CondBranch::open(&fb, cond, labels())
        .expect("open")
        .otherwise(&fb, None)
        .expect("otherwise, with no value")
        .seal(&fb, i64t.into(), Some(x.into()), "answer")
        .expect_err("an else value with no then value is not a phi");
}
