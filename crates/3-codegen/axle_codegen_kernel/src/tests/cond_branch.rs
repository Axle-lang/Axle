//! [`CondBranch`], [`CondGuard`] and [`NullGuard`] — the two-way branch on a
//! condition and its one-armed forms.
//!
//! The properties here are the ones invisible in the source of a hand-rolled
//! copy: the φ is keyed on each arm's **exit** block rather than its entry, an
//! arm that terminated itself contributes no incoming instead of a wrong one,
//! and a guard opened on the wrong edge runs the wrong body. The first two are
//! reported by `verify()` far from the site that caused them and the third is
//! not reported at all, which is the argument for the engine.

use inkwell::context::Context;
use inkwell::types::BasicType;
use inkwell::AddressSpace;

use super::i64_fn_fixture;
use crate::builder::{IntCmp, OrderRel};
use crate::ir::{Addr, FnBuilder};
use crate::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge, NullGuard,
    NullGuardLabels,
};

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
        .seal(
            &fb,
            i64t.as_basic_type_enum(),
            Some(negated.into()),
            "answer",
        )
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
        .seal(&fb, i64t.as_basic_type_enum(), Some(x.into()), "answer")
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
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the then arm returns");
    let br = br
        .otherwise(&fb, Some(x.into()))
        .expect("otherwise, over a terminated arm");
    let joined = br
        .seal(&fb, i64t.as_basic_type_enum(), Some(x.into()), "answer")
        .expect("seal");
    fb.ret(Some(&joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        !ir.contains("%yes ]"),
        "an arm that returned is not a predecessor of the join:\n{ir}"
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
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the condition");
    let br = CondBranch::open(&fb, cond, labels()).expect("open");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the then arm returns");
    let br = br.otherwise(&fb, None).expect("otherwise");
    fb.ret(Some(&x)).expect("the else arm returns");
    br.seal(&fb, i64t.as_basic_type_enum(), Some(x.into()), "answer")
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
        emitted.get_opcode(),
        inkwell::values::InstructionOpcode::Br,
        "the handed-back instruction is the region's own branch"
    );
    br.otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");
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
    fb.ret(Some(&i64t.const_zero()))
        .expect("the guarded body returns");
    guard.close(&fb).expect("close over a terminated body");
    fb.ret(Some(&x)).expect("the join returns");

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
            compare: "isnull",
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
            compare: "isnull",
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
            compare: "isnull",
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
            compare: "isnull",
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
        "the block the body started in is not a predecessor of the join:\n{ir}"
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
            compare: "isnull",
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
        let ctx = Context::create();
        let (module, builder, f) = i64_fn_fixture(&ctx);
        let fb = FnBuilder::new(&ctx, &builder);
        let i64t = ctx.i64_type();
        let x = f
            .get_nth_param(0)
            .expect("the fixture takes one i64")
            .into_int_value();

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
        fb.ret(Some(&x)).expect("the join returns");

        assert_valid!(module);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains(expected),
            "{edge:?} must emit `{expected}`:\n{ir}"
        );
    }
}

/// A region whose arms disagree about producing a value is refused, not built.
///
/// The φ would have one incoming and the join two predecessors — valid to
/// construct, rejected by `verify()` far from the arm that skipped its value.
#[test]
fn test_cond_branch_seal_refuses_arms_that_disagree_about_a_value() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let x = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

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
        .seal(&fb, i64t.as_basic_type_enum(), Some(x.into()), "answer")
        .expect_err("an else value with no then value is not a phi");
}
