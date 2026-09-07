//! [`CondBranch`] and [`CondGuard`] — the two-way branch on a condition.
//!
//! The properties here are the ones invisible in the source of a hand-rolled
//! copy: the φ is keyed on each arm's **exit** block rather than its entry, an
//! arm that terminated itself contributes no incoming instead of a wrong one,
//! and a region with no `otherwise` is the one-armed guard with an empty else
//! that still reaches the join. All three are reported by `verify()` far from
//! the site that caused them, which is the argument for the engine.

use super::i64_fn_fixture;
use crate::{CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, FnBuilder};
use inkwell::context::Context;
use inkwell::types::BasicType;
use inkwell::IntPredicate;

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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let mut br = CondBranch::open(&fb, cond, labels()).expect("open in the entry block");
    let doubled = fb.int_add(x, x, "doubled").expect("the then arm's work");
    br.otherwise(&fb, Some(doubled.into())).expect("otherwise");
    let negated = fb.int_sub(i64t.const_zero(), x, "neg").expect("else work");
    let joined = br
        .seal(&fb, i64t.as_basic_type_enum(), negated.into(), "answer")
        .expect("seal");

    fb.ret(Some(&joined)).expect("the join returns the phi");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let mut br = CondBranch::open(&fb, cond, labels()).expect("open");

    // The then arm's own two-way branch: it ends in `inner.merge`, not `yes`.
    let inner_then = fb.append_in(f, "inner.then");
    let inner_merge = fb.append_in(f, "inner.merge");
    fb.cond_br(cond, inner_then, inner_merge)
        .expect("the arm's own guard");
    fb.position(inner_then);
    fb.br(inner_merge).expect("the guarded side rejoins");
    fb.position(inner_merge);
    let inner = fb.int_add(x, x, "inner.value").expect("the arm's value");

    br.otherwise(&fb, Some(inner.into())).expect("otherwise");
    let joined = br
        .seal(&fb, i64t.as_basic_type_enum(), x.into(), "answer")
        .expect("seal");
    fb.ret(Some(&joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let mut br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the then arm returns");
    br.otherwise(&fb, Some(x.into()))
        .expect("otherwise, over a terminated arm");
    let joined = br
        .seal(&fb, i64t.as_basic_type_enum(), x.into(), "answer")
        .expect("seal");
    fb.ret(Some(&joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        !ir.contains("%yes ]"),
        "an arm that returned is not a predecessor of the join:\n{ir}"
    );
}

/// Closed without `otherwise`, the region is the one-armed guard: the else
/// block is empty and falls through to the join, and both are reachable.
#[test]
fn test_cond_branch_without_otherwise_is_a_one_armed_guard() {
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
    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.store(slot, x).expect("the guarded write");
    br.close(&fb).expect("close");

    let read = fb
        .load(i64t.as_basic_type_enum(), slot, "read")
        .expect("the join reads the slot");
    fb.ret(Some(&read)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        !ir.contains("phi "),
        "a valueless region owes no phi:\n{ir}"
    );
    assert!(
        ir.contains("no:"),
        "the empty else block still exists and reaches the join:\n{ir}"
    );
}

/// Both arms dead: the join is unreachable, and `Diamond::seal` caps it rather
/// than leaving a block with no terminator.
#[test]
fn test_cond_branch_with_both_arms_terminated_caps_the_join() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let mut br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the then arm returns");
    br.otherwise(&fb, None).expect("otherwise");
    fb.ret(Some(&x)).expect("the else arm returns");
    br.seal(&fb, i64t.as_basic_type_enum(), x.into(), "answer")
        .expect("seal caps the unreachable join");

    assert_valid!(module);
}

/// The `cond_br` is handed back so a caller with a branch-weight profile can
/// annotate it — the kernel has no view on which side is hot.
#[test]
fn test_cond_branch_hands_back_the_branch_it_emitted() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    let emitted = br.branch();
    assert_eq!(
        emitted.get_opcode(),
        inkwell::values::InstructionOpcode::Br,
        "the handed-back instruction is the region's own branch"
    );
    br.close(&fb).expect("close");
    fb.ret(Some(&x)).expect("the join returns");
    assert_valid!(module);
}

/// The one-armed form emits two blocks, not three: no empty `else` sits in the
/// dump for a reader to account for.
#[test]
fn test_cond_guard_emits_no_else_block() {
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
    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let guard = CondGuard::open(
        &fb,
        cond,
        CondGuardLabels {
            work: "work",
            join: "after",
        },
    )
    .expect("open");
    fb.store(slot, x).expect("the guarded write");
    guard.close(&fb).expect("close");

    let read = fb
        .load(i64t.as_basic_type_enum(), slot, "read")
        .expect("the join reads the slot");
    fb.ret(Some(&read)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert_eq!(
        f.count_basic_blocks(),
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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let guard = CondGuard::open(
        &fb,
        cond,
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
    fb.ret(Some(&x)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("inner:") && ir.contains("br label %after"),
        "the block the body ends in reaches the join:\n{ir}"
    );
}

/// A body that terminated itself gets no branch: a second terminator is
/// invalid IR, and the join stays reachable through the false edge alone.
#[test]
fn test_cond_guard_leaves_a_self_terminated_body_alone() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let cond = fb
        .int_compare(IntPredicate::SGT, x, i64t.const_zero(), "positive")
        .expect("the condition");
    let guard = CondGuard::open(
        &fb,
        cond,
        CondGuardLabels {
            work: "work",
            join: "after",
        },
    )
    .expect("open");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the guarded body returns");
    guard.close(&fb).expect("close over a terminated body");
    fb.ret(Some(&x)).expect("the join returns");

    assert_valid!(module);
}
