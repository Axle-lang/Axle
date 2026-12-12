//! Unit tests of the `cmp` module.

use super::*;

/// Both stamps, so a test of an operator that ignores signedness runs under each.
const SIGNEDNESSES: [ScalarSignedness; 2] = [ScalarSignedness::Signed, ScalarSignedness::Unsigned];

#[test]
fn test_float_predicate_orderings_map_to_their_ordered_relation() {
    assert_eq!(float_predicate(CmpOp::Eq), FloatCmp::Eq);
    assert_eq!(float_predicate(CmpOp::Less), FloatCmp::Lt);
    assert_eq!(float_predicate(CmpOp::LessEq), FloatCmp::Le);
    assert_eq!(float_predicate(CmpOp::Greater), FloatCmp::Gt);
    assert_eq!(float_predicate(CmpOp::GreaterEq), FloatCmp::Ge);
}

/// `!=` is the unordered predicate, not `Eq` negated by the caller: a NaN
/// operand must answer true.
#[test]
fn test_float_predicate_not_equal_is_the_unordered_one() {
    assert_eq!(float_predicate(CmpOp::NotEq), FloatCmp::Ne);
    assert_ne!(float_predicate(CmpOp::NotEq), float_predicate(CmpOp::Eq));
}

#[test]
fn test_int_predicate_equality_ignores_the_signedness_stamp() {
    for signedness in SIGNEDNESSES {
        assert_eq!(int_predicate(CmpOp::Eq, signedness), IntCmp::Eq);
        assert_eq!(int_predicate(CmpOp::NotEq, signedness), IntCmp::Ne);
    }
}

#[test]
fn test_int_predicate_orderings_under_a_signed_stamp_are_signed() {
    let signedness = ScalarSignedness::Signed;
    assert_eq!(
        int_predicate(CmpOp::Less, signedness),
        IntCmp::signed(OrderRel::Lt)
    );
    assert_eq!(
        int_predicate(CmpOp::LessEq, signedness),
        IntCmp::signed(OrderRel::Le)
    );
    assert_eq!(
        int_predicate(CmpOp::Greater, signedness),
        IntCmp::signed(OrderRel::Gt)
    );
    assert_eq!(
        int_predicate(CmpOp::GreaterEq, signedness),
        IntCmp::signed(OrderRel::Ge)
    );
}

#[test]
fn test_int_predicate_orderings_under_an_unsigned_stamp_are_unsigned() {
    let signedness = ScalarSignedness::Unsigned;
    assert_eq!(
        int_predicate(CmpOp::Less, signedness),
        IntCmp::unsigned(OrderRel::Lt)
    );
    assert_eq!(
        int_predicate(CmpOp::LessEq, signedness),
        IntCmp::unsigned(OrderRel::Le)
    );
    assert_eq!(
        int_predicate(CmpOp::Greater, signedness),
        IntCmp::unsigned(OrderRel::Gt)
    );
    assert_eq!(
        int_predicate(CmpOp::GreaterEq, signedness),
        IntCmp::unsigned(OrderRel::Ge)
    );
    assert_ne!(
        int_predicate(CmpOp::Less, signedness),
        int_predicate(CmpOp::Less, ScalarSignedness::Signed)
    );
}
