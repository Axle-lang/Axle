//! [`CountedLoop`] coverage — the blocks it appends, the predicate the count
//! order picks, and what it does with a body that terminated itself.

use inkwell::context::Context;
use inkwell::types::BasicType;

use super::i64_fn_fixture;
use crate::compare::Signedness;
use crate::ir::{Addr, FnBuilder};
use crate::regions::{CountedLoop, CountedLoopLabels};

fn labels() -> CountedLoopLabels<'static> {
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

/// The whole shape, verified by LLVM: a counter zeroed on entry, a header that
/// tests it, a body, a latch that increments and branches back, and an exit
/// the builder is left at.
#[test]
fn test_counted_loop_emits_a_verifiable_counted_walk() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let bound = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let slot = Addr::assume(
        fb.alloca_in_entry(i64t, "i.slot").expect("a counter slot"),
        i64t.as_basic_type_enum(),
    );

    let walk = CountedLoop::open(&fb, slot, bound, Signedness::Unsigned, labels()).expect("open");
    // The body's work is dead on purpose: a value defined here does not
    // dominate the exit, and returning it would be a test bug rather than an
    // engine one.
    fb.int_add(walk.iv(), walk.iv(), "body").expect("body work");
    walk.close(&fb).expect("close");
    fb.ret(Some(&i64t.const_zero())).expect("the exit returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("loop.head:") && ir.contains("loop.cont:") && ir.contains("loop.exit:"),
        "each block keeps the label the caller named:\n{ir}"
    );
    assert!(
        ir.contains("br label %loop.head"),
        "the latch closes the back edge:\n{ir}"
    );
}

/// The order picks the predicate, and picking the wrong one is the failure
/// nothing downstream reports: an unsigned count near `i64::MAX` reads as
/// negative under `slt`, so the loop runs zero times and the walk silently
/// does nothing. Asserted on the branch text, not on `verify()`.
#[test]
fn test_count_order_decides_the_header_predicate() {
    for (order, expected) in [
        (Signedness::Signed, "icmp slt"),
        (Signedness::Unsigned, "icmp ult"),
    ] {
        let ctx = Context::create();
        let (module, builder, f) = i64_fn_fixture(&ctx);
        let fb = FnBuilder::new(&ctx, &builder);
        let i64t = ctx.i64_type();
        let bound = f
            .get_nth_param(0)
            .expect("the fixture takes one i64")
            .into_int_value();
        let slot = Addr::assume(
            fb.alloca_in_entry(i64t, "i.slot").expect("a counter slot"),
            i64t.as_basic_type_enum(),
        );

        let walk = CountedLoop::open(&fb, slot, bound, order, labels()).expect("open");
        walk.close(&fb).expect("close");
        fb.ret(Some(&i64t.const_zero())).expect("the exit returns");

        assert_valid!(module);
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains(expected),
            "{order:?} must emit `{expected}`:\n{ir}"
        );
    }
}

/// A slot that does not hold the bound's type is refused.
///
/// Opaque pointers make the mismatch invisible to LLVM: the header would load
/// the bound's width out of a slot sized for another, which is a stack
/// overread when the load is the wider of the two and reads a neighbouring
/// slot when it is not. Nothing downstream reports either.
#[test]
fn test_counted_loop_refuses_a_slot_that_holds_another_type() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i32t = ctx.i32_type();
    let bound = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let narrow = Addr::assume(
        fb.alloca_in_entry(i32t, "i.slot").expect("a counter slot"),
        i32t.as_basic_type_enum(),
    );

    assert!(
        CountedLoop::open(&fb, narrow, bound, Signedness::Unsigned, labels()).is_err(),
        "an i32 slot cannot count an i64 bound"
    );
}

/// A body that terminated itself gets no fall-through to the latch — a second
/// terminator is invalid IR — and the loop still closes, the back edge being
/// reached by the paths that did not terminate.
#[test]
fn test_counted_loop_leaves_a_self_terminated_body_alone() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let bound = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let slot = Addr::assume(
        fb.alloca_in_entry(i64t, "i.slot").expect("a counter slot"),
        i64t.as_basic_type_enum(),
    );

    let walk = CountedLoop::open(&fb, slot, bound, Signedness::Unsigned, labels()).expect("open");
    fb.ret(Some(&i64t.const_zero()))
        .expect("the body returns out of the loop");
    walk.close(&fb).expect("close over a terminated body");
    fb.ret(Some(&i64t.const_zero())).expect("the exit returns");

    assert_valid!(module);
}

/// The latch is handed back so a body that branches away on its own — an inner
/// guard skipping the rest of an iteration — rejoins the loop rather than
/// leaving it.
#[test]
fn test_counted_loop_hands_back_a_latch_the_body_can_rejoin() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let bound = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let slot = Addr::assume(
        fb.alloca_in_entry(i64t, "i.slot").expect("a counter slot"),
        i64t.as_basic_type_enum(),
    );

    let walk = CountedLoop::open(&fb, slot, bound, Signedness::Unsigned, labels()).expect("open");
    fb.br(walk.latch()).expect("the body skips to the latch");
    walk.close(&fb).expect("close");
    fb.ret(Some(&i64t.const_zero())).expect("the exit returns");

    assert_valid!(module);
}
