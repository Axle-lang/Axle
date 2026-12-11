//! [`GuardChain`] — one test block per branch, a shared hit, a miss reached
//! only by the last failure, and one φ.

use axle_common::IntBits;

use crate::builder::{IntCmp, OrderRel};
use crate::ir::Context;
use crate::regions::{GuardChain, GuardChainLabels};
use crate::tests::i64_fn_fixture;

/// The block a test `index` falls through to.
fn test_block(index: usize) -> String {
    format!("test{index}")
}

/// Two predicates are tested in two blocks: neither sub-pattern runs in the
/// other's block, the hit is shared, and the last failure reaches `miss`.
#[test]
fn test_guard_chain_tests_each_branch_in_its_own_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .expect("an i64 parameter");
    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("the first predicate");
    let negative = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_zero(),
            "negative",
        )
        .expect("the second predicate");

    let mut chain = GuardChain::open(
        &fb,
        GuardChainLabels {
            hit: "hit",
            miss: "miss",
            join: "join",
            test: test_block,
        },
    )
    .expect("open the chain");
    chain.test(&fb, positive, 1).expect("first link");
    chain.test(&fb, negative, 2).expect("second link");
    let folded = chain
        .seal(&fb, fb.const_bool(true), fb.const_bool(false), "folded")
        .expect("seal the chain");
    // The fixture function returns `i64`, the folded predicate is an `i1`.
    let widened = fb
        .int_z_extend(folded.as_int(), i64t, "widened")
        .expect("widen the predicate to the return type");
    fb.ret(Some(widened.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert_eq!(
        f.block_count(),
        6,
        "entry, hit, miss, join and two test blocks:\n{ir}"
    );
    assert!(
        ir.contains("br i1 %positive, label %hit, label %test1"),
        "a failing first test falls to the second test:\n{ir}"
    );
    assert!(
        ir.contains("br i1 %negative, label %hit, label %test2"),
        "a failing second test falls to the miss block:\n{ir}"
    );
    assert!(
        ir.contains("phi i1"),
        "the join carries the folded predicate:\n{ir}"
    );
}
