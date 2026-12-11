//! The in-bounds evidence.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_from_const_bound_covers_the_last_index_and_refuses_an_empty_length() {
    let ctx = Context::new();
    let word = ctx.types().int(IntBits::B64);
    let last = word.const_bits(LAST_INDEX, SignFill::Zeroed);

    let proof = InBounds::from_const_bound(last, LENGTH).expect("the last index is covered");

    assert_eq!(proof.index(), last, "the proof names the index it checked");
    assert_eq!(proof.origin(), ProofOrigin::ConstChecked);
    assert!(
        InBounds::from_const_bound(word.const_zero(), 1).is_some(),
        "index 0 is covered by a one-element allocation"
    );
    assert!(
        InBounds::from_const_bound(word.const_zero(), 0).is_none(),
        "no index is in range of an empty allocation"
    );
}

#[test]
fn test_from_const_bound_refuses_an_index_that_is_not_a_constant() {
    let ctx = Context::new();
    let (_module, _builder, f) = i64_fn_fixture(&ctx);

    assert!(
        InBounds::from_const_bound(i64_param(f), LENGTH).is_none(),
        "a runtime index cannot be checked by the kernel at emission"
    );
}

#[test]
fn test_from_const_bound_reads_a_narrow_all_ones_index_as_unsigned() {
    let ctx = Context::new();
    let all_ones = ctx.types().int(IntBits::B8).const_all_ones();

    assert!(
        InBounds::from_const_bound(all_ones, BYTE_ALL_ONES_UNSIGNED).is_none(),
        "an i8 of all ones is 255 as an index, not -1"
    );
    assert!(
        InBounds::from_const_bound(all_ones, BYTE_ALL_ONES_UNSIGNED + 1).is_some(),
        "and a length of 256 covers it"
    );
}

#[test]
fn test_from_const_bound_holds_at_the_top_of_the_u64_range() {
    let ctx = Context::new();
    let word = ctx.types().int(IntBits::B64);
    let max = word.const_bits(u64::MAX, SignFill::Zeroed);
    let below_max = word.const_bits(u64::MAX - 1, SignFill::Zeroed);

    assert!(
        InBounds::from_const_bound(max, u64::MAX).is_none(),
        "an index equal to the length is out of range even at the widest length"
    );
    assert!(InBounds::from_const_bound(below_max, u64::MAX).is_some());
}

#[test]
fn test_assume_static_trusts_the_caller_for_an_index_it_cannot_check() {
    const REASON: &str = "a stamped element count bounds this index";
    let ctx = Context::new();
    let (_module, _builder, f) = i64_fn_fixture(&ctx);
    let runtime_index = i64_param(f);

    let proof = InBounds::assume_static(runtime_index, REASON);

    assert_eq!(proof.origin(), ProofOrigin::Asserted);
    assert_eq!(
        proof.reason(),
        REASON,
        "the caller's reason travels with the claim"
    );
    assert_eq!(proof.index(), runtime_index);
}
