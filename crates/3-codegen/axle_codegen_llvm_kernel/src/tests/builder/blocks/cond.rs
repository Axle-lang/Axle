//! [`Cond`] coverage — that the combinators emit one-bit operations and
//! that a predicate keeps its `i1` shape across them.

use axle_common::IntBits;

use crate::builder::{IntCmp, OrderRel};
use crate::calls::FnParams;
use crate::ir::{Cond, Context};
use crate::tests::i64_fn_fixture;
use crate::types::Packing;
use crate::widths::SignFill;

/// The combinations stay inside the type and emit the one-bit instructions.
///
/// Asserted on the emitted text rather than on `verify()`: an integer `and`
/// over two `i1`s is valid IR and computes the same thing, so nothing
/// downstream would report the difference — what would be lost is the type,
/// and with it the next caller's inability to hand a truncated integer to a
/// branch.
#[test]
fn test_cond_combinations_emit_one_bit_operations() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("a comparison");
    let small = fb
        .int_compare(
            IntCmp::signed(OrderRel::Lt),
            x,
            i64t.const_bits(64, SignFill::Zeroed),
            "small",
        )
        .expect("another");

    let both = fb.cond_and(positive, small, "both").expect("and");
    let either = fb.cond_or(positive, small, "either").expect("or");
    let neither = fb.cond_not(either, "neither").expect("not");
    let answer = fb.cond_and(both, neither, "answer").expect("and again");

    // Widened because the fixture returns `i64`; the point of the test is the
    // three instructions above, not what the function answers.
    let wide = fb
        .int_z_extend(answer.as_int(), i64t, "wide")
        .expect("a predicate widens explicitly");
    fb.ret(Some(wide.into())).expect("the answer returns");

    assert_valid!(module);
    let ir = module.ir_text();
    for expected in [
        "and i1 %positive, %small",
        "or i1 %positive, %small",
        "xor i1 %either, true",
    ] {
        assert!(ir.contains(expected), "expected `{expected}`:\n{ir}");
    }
}

/// A predicate reaches a branch without a cast, and reaches a `bool` slot with
/// one call that says what it is doing.
#[test]
fn test_a_cond_branches_directly_and_stores_through_as_int() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let positive = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            i64t.const_zero(),
            "positive",
        )
        .expect("a comparison");
    let slot = fb
        .alloca_in_entry(ctx.types().bool(), "flag")
        .expect("a bool slot");
    fb.store(slot, positive.as_int())
        .expect("the flag is stored");

    let then = fb.append_in(f, "then");
    let els = fb.append_in(f, "else");
    fb.cond_br(positive, then, els).expect("the branch");
    fb.position(then);
    fb.ret(Some(i64t.const_bits(1, SignFill::Zeroed).into()))
        .expect("then");
    fb.position(els);
    fb.ret(Some(i64t.const_zero().into())).expect("else");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("store i1 %positive"),
        "the flag is stored at one bit, not widened behind the caller's back:\n{ir}"
    );
}

/// The two constant questions, and why they are not one.
///
/// A guard that never trips is folded away; a guard that always trips is left
/// standing, because it is a caller computing something it did not mean. An
/// assumption is the other way round — `assume(true)` tells the optimiser
/// nothing and is worth dropping.
#[test]
fn test_the_constant_questions_answer_for_their_own_situation() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let never = fb.const_bool(false);
    let always = fb.const_bool(true);

    assert!(never.is_const_false() && !never.is_const_true());
    assert!(always.is_const_true() && !always.is_const_false());

    let x = _f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let runtime = fb
        .int_compare(
            IntCmp::signed(OrderRel::Gt),
            x,
            ctx.types().int(IntBits::B64).const_zero(),
            "p",
        )
        .expect("a runtime comparison");
    assert!(
        !runtime.is_const_false() && !runtime.is_const_true(),
        "a comparison of a parameter is neither constant"
    );
}

/// An overflow intrinsic's second field is a truth, and comes back as one — so
/// the guard that reads it branches without a cast, which is every caller.
#[test]
fn test_the_overflow_bit_comes_back_as_a_predicate() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let pair_ty = ctx
        .types()
        .struct_of(&[i64t.into(), ctx.types().bool().into()], Packing::Padded);
    let intrinsic = module.declare_function(
        "llvm.umul.with.overflow.i64",
        FnParams::new().and(i64t).and(i64t).fn_type(pair_ty),
        None,
    );
    let (value, overflowed) = fb
        .call_overflow_intrinsic(intrinsic, x, x, "call", "value", "ovf")
        .expect("the intrinsic answers a pair");

    let bad = fb.append_in(f, "bad");
    let ok = fb.append_in(f, "ok");
    fb.cond_br(overflowed, bad, ok)
        .expect("the overflow bit branches with no cast");
    fb.position(bad);
    fb.ret(Some(i64t.const_zero().into())).expect("bad");
    fb.position(ok);
    fb.ret(Some(value.into())).expect("ok");

    assert_valid!(module);
}

/// `assume` is the door in, and it is the only one: what it takes is the
/// caller's word, which is why nothing else converts an integer.
#[test]
fn test_assume_is_the_only_way_in_from_an_integer() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let raw = ctx.types().bool().const_bits(1, SignFill::Zeroed);
    let taken = Cond::assume(raw);

    let then = fb.append_in(f, "then");
    let els = fb.append_in(f, "else");
    fb.cond_br(taken, then, els).expect("the branch");
    fb.position(then);
    fb.ret(Some(i64t.const_zero().into())).expect("then");
    fb.position(els);
    fb.ret(Some(i64t.const_zero().into())).expect("else");

    assert_valid!(module);
}
