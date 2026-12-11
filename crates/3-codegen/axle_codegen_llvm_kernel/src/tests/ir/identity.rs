//! [`SsaIdentity`] / [`LlvmTypeIdentity`] coverage — that two values keyed on
//! them share a cache slot only when they are the same value.

use axle_common::IntBits;

use crate::ir::Context;
use crate::ir::{LlvmTypeIdentity, SsaIdentity};
use crate::widths::SignFill;

/// Two instructions with identical operands are two instructions, and the
/// whole point of keying a CSE cache on identity is that they do not share a
/// slot. Structural equality would say the opposite.
#[test]
fn test_ssa_id_separates_two_instructions_with_equal_operands() {
    let ctx = Context::new();
    let (_module, builder, f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let first = fb.int_add(x, x, "a").expect("the first add");
    let second = fb.int_add(x, x, "b").expect("the second, same operands");

    assert_ne!(
        first.ssa_id(),
        second.ssa_id(),
        "two instructions must not share a cache slot however alike they read"
    );
    assert_eq!(first.ssa_id(), first.ssa_id(), "an identity is stable");
}

/// The same SSA value reached through two bindings is one value — the question
/// an idiom asks when it wants to know whether two operands are literally the
/// same definition.
#[test]
fn test_ssa_id_is_equal_for_two_names_of_one_value() {
    let ctx = Context::new();
    let (_module, builder, f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let sum = fb.int_add(x, x, "sum").expect("an add");
    let alias = sum;

    assert_eq!(sum.ssa_id(), alias.ssa_id());
}

/// LLVM interns types, so one type asked for twice is one identity — which is
/// what lets a GEP cache key carry the element type at all.
#[test]
fn test_llvm_type_id_is_equal_for_one_interned_type() {
    let ctx = Context::new();
    assert_eq!(
        ctx.types().int(IntBits::B64).llvm_type_id(),
        ctx.types().int(IntBits::B64).llvm_type_id(),
        "an interned type has one identity"
    );
    assert_ne!(
        ctx.types().int(IntBits::B64).llvm_type_id(),
        ctx.types().int(IntBits::B32).llvm_type_id(),
        "two types do not share one"
    );
}

/// A value identity and a type identity come from unrelated LLVM tables. They
/// are separate Rust types so a key cannot hold one where it means the other —
/// this asserts the two spellings answer, which is what the type separation
/// then makes unmixable.
#[test]
fn test_a_value_and_a_type_answer_through_different_traits() {
    let ctx = Context::new();
    let i64t = ctx.types().int(IntBits::B64);
    let konst = i64t.const_bits(7, SignFill::Zeroed);

    let _value = konst.ssa_id();
    let _ty = i64t.llvm_type_id();
}
