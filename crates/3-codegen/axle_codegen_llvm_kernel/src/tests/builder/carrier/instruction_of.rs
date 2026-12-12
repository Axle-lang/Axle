//! [`instruction_of`](crate::downcast::instruction_of) coverage — which values answer
//! with the instruction that produced them and which answer with nothing.

use axle_common::IntBits;

use crate::downcast::instruction_of;
use crate::ir::Context;
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

/// A value produced by an instruction answers with it — the question every
/// site that annotates a value (an alignment, a `!range`, a fast-math flag)
/// asks first, since all three live on the instruction and never on the value.
#[test]
fn test_instruction_of_answers_for_an_emitted_instruction() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let sum = fb.int_add(x, x, "sum").expect("an add");

    assert!(instruction_of(sum.into()).is_some());
}

/// A constant came from no instruction, and neither did a parameter. Answering
/// one anyway would annotate something that is not there.
#[test]
fn test_instruction_of_is_absent_for_a_constant_and_a_parameter() {
    let ctx = Context::new();
    let (_module, _builder, f) = i64_fn_fixture(&ctx);
    let konst = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(7, SignFill::Zeroed);
    let param = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    assert!(instruction_of(konst.into()).is_none());
    assert!(instruction_of(param.into()).is_none());
}

/// Every `BasicValueEnum` arm is named, which is what the copy carrying
/// `_ => None` lost: a value shape it did not list annotated nothing, silently.
/// A pointer and a vector are two arms that copy would have dropped.
#[test]
fn test_instruction_of_covers_the_arms_a_partial_copy_would_drop() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let slot = fb
        .alloca(i64t, "slot")
        .expect("an alloca is an instruction producing a pointer");
    assert!(
        instruction_of(slot.into()).is_some(),
        "a pointer-valued instruction answers"
    );

    let vec_ty = ctx.types().vector(i64t, 2).unwrap();
    let splat = fb
        .insert_element(vec_ty.undef(), x, i64t.const_zero(), "splat")
        .expect("an insertelement is an instruction producing a vector");
    assert!(
        instruction_of(splat.into()).is_some(),
        "a vector-valued instruction answers"
    );
}
