//! [`NullGuard`] — the one-armed form over a pointer's nullness, and the
//! seal that joins the work's answer with the skip value.

use axle_common::IntBits;

use crate::ir::{Addr, Context};
use crate::regions::{NullGuard, NullGuardLabels};
use crate::tests::{i64_fn_fixture, is_conditional_branch};
use crate::widths::SignFill;

/// The guard hands its branch back rather than annotating it: which side of a
/// null test is hot is a judgement about the program, and the caller is the one
/// holding it.
#[test]
fn null_guard_hands_back_the_branch_it_emitted() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let ptr_ty = ctx.types().pointer();
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty), "p")
        .unwrap()
        .as_pointer()
        .unwrap();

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
        is_conditional_branch(guard.branch()),
        "the guard's branch is the conditional one a profile attaches to"
    );
    guard.close(&fb).unwrap();
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .unwrap();

    assert_valid!(module);
}

/// The shape `?.` lowers to: a slot pre-set to the answer for null, written
/// again under the guard, and read once at the join. The null path costs no
/// block of its own — the guard branches straight there — so the function holds
/// entry, work and join and nothing else.
#[test]
fn null_guard_join_reads_the_slot_both_paths_left_written() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let ptr_ty = ctx.types().pointer();
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty), "p")
        .unwrap()
        .as_pointer()
        .unwrap();

    let slot = Addr::assume(fb.alloca_in_entry(i64t, "slot").unwrap(), i64t);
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
    fb.store_at(slot, i64t.const_bits(42, SignFill::Zeroed))
        .unwrap();
    guard.close(&fb).unwrap();

    let merged = fb.load_at(slot, "val").unwrap();
    fb.ret(Some(merged)).unwrap();

    assert_eq!(
        f.block_count(),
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
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let ptr_ty = ctx.types().pointer();
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty), "p")
        .unwrap()
        .as_pointer()
        .unwrap();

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
    let answer = fb.int_add(
        i64t.const_bits(1, SignFill::Zeroed),
        i64t.const_bits(2, SignFill::Zeroed),
        "sum",
    );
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
    fb.ret(Some(merged)).unwrap();

    assert_valid!(module);
    let ir = module.ir_text();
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
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let ptr_ty = ctx.types().pointer();
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty), "p")
        .unwrap()
        .as_pointer()
        .unwrap();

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
    let answer = fb.int_add(
        i64t.const_bits(1, SignFill::Zeroed),
        i64t.const_bits(2, SignFill::Zeroed),
        "sum",
    );
    let merged = guard
        .seal(
            &fb,
            i64t.into(),
            answer.unwrap().into(),
            i64t.const_zero().into(),
            "answer",
        )
        .unwrap();
    fb.ret(Some(merged)).unwrap();

    assert_valid!(module);
    let ir = module.ir_text();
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
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let ptr_ty = ctx.types().pointer();
    let holder = fb.alloca_in_entry(ptr_ty, "holder").unwrap();
    let ptr = fb
        .load_at(Addr::assume(holder, ptr_ty), "p")
        .unwrap()
        .as_pointer()
        .unwrap();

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
    fb.ret(Some(i64t.const_bits(7, SignFill::Zeroed).into()))
        .unwrap();
    let merged = guard
        .seal(
            &fb,
            i64t.into(),
            i64t.const_bits(9, SignFill::Zeroed).into(),
            i64t.const_zero().into(),
            "answer",
        )
        .unwrap();
    fb.ret(Some(merged)).unwrap();

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        !ir.contains("%work ]"),
        "a body that returned is not a predecessor of the join:\n{ir}"
    );
}
