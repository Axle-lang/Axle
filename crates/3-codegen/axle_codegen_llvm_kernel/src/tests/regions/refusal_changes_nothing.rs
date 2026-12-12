//! A refused region open, or a refused link of a chain, leaves the function as
//! it was found.
//!
//! A region appends its blocks before it asks LLVM to emit the branch that uses
//! them. When that branch is refused because the current block already ends in
//! a terminator, the error comes back but the appended blocks stay behind,
//! unterminated and unreachable. The function's block count is the observable
//! that shows it.

use axle_common::IntBits;

use crate::compare::Signedness;
use crate::ir::{Addr, Context};
use crate::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, CountedLoop, CountedLoopLabels,
    FastPath, FastPathLabels, GuardChain, GuardChainLabels, GuardedEdge,
};
use crate::tests::i64_fn_fixture;

fn test_label(index: usize) -> String {
    format!("test{index}")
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

/// The entry block already ends in `ret`, so the `cond_br` that opens the
/// region is refused. The then, else and join blocks it appended must not
/// survive the refusal.
#[test]
fn test_cond_branch_refused_open_on_a_terminated_block_adds_no_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the entry returns");
    let before = f.block_count();

    let refused = CondBranch::open(
        &fb,
        fb.const_bool(true),
        CondBranchLabels {
            then: "then",
            els: "else",
            join: "join",
        },
    );

    assert!(refused.is_err(), "a branch cannot follow a terminator");
    assert_eq!(
        f.block_count(),
        before,
        "a refused open must not leave its arms behind"
    );
}

/// As [`CondBranch`]: the work and join blocks of a one-armed guard are
/// appended before its `cond_br` is refused.
#[test]
fn test_cond_guard_refused_open_on_a_terminated_block_adds_no_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the entry returns");
    let before = f.block_count();

    let refused = CondGuard::open(
        &fb,
        fb.const_bool(true),
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: "work",
            join: "after",
        },
    );

    assert!(refused.is_err(), "a guard cannot follow a terminator");
    assert_eq!(
        f.block_count(),
        before,
        "a refused guard must not leave its work and join blocks behind"
    );
}

/// The counter slot holds `i32` and the bound is `i64`. The refusal comes after
/// the four loop blocks have been appended, so the function keeps them.
#[test]
fn test_counted_loop_refused_slot_adds_no_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let bound = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let narrow = Addr::assume(
        fb.alloca_in_entry(i32t, "i.slot").expect("a counter slot"),
        i32t,
    );
    let before = f.block_count();

    let refused = CountedLoop::open(&fb, narrow, bound, Signedness::Unsigned, counted_labels());

    assert!(refused.is_err(), "an i32 slot cannot count an i64 bound");
    assert_eq!(
        f.block_count(),
        before,
        "a refused loop must not leave its header, body, latch and exit behind"
    );
}

/// A precondition test after the hot path has returned. Its `next` block is
/// appended before the `cond_br` from the terminated block is refused.
#[test]
fn test_fast_path_refused_require_on_a_terminated_block_adds_no_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let fast = FastPath::open(
        &fb,
        FastPathLabels {
            fallback: "fallback",
            join: "join",
        },
    )
    .expect("open the fast path");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the hot path returns on its own");
    let before = f.block_count();

    let refused = fast.require(&fb, fb.const_bool(true), "next");

    assert!(refused.is_err(), "a test cannot follow a terminator");
    assert_eq!(
        f.block_count(),
        before,
        "a refused precondition must not leave its pass block behind"
    );
}

/// A chain link after the current test block has returned. The next test
/// block is appended before the `cond_br` from the terminated block is refused.
#[test]
fn test_guard_chain_refused_link_on_a_terminated_block_adds_no_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let mut chain = GuardChain::open(
        &fb,
        GuardChainLabels {
            hit: "hit",
            miss: "miss",
            join: "join",
            test: test_label,
        },
    )
    .expect("open the chain");
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the first test block returns");
    let before = f.block_count();

    let refused = chain.test(&fb, fb.const_bool(true), 1);

    assert!(refused.is_err(), "a link cannot follow a terminator");
    assert_eq!(
        f.block_count(),
        before,
        "a refused link must not leave its next test block behind"
    );
}
