//! Tests for `HirExpr::is_all_zero_bits`: a literal whose bits an allocator's zeroed
//! memory would already hold. A negative zero and a string are not among them.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, StringId};
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};

fn of(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

#[test]
fn test_is_all_zero_bits_an_integer_zero_is_all_zero_bits() {
    assert!(of(HirExprKind::IntLiteral(0)).is_all_zero_bits());
}

#[test]
fn test_is_all_zero_bits_a_nonzero_integer_is_not() {
    for value in [1, -1, i128::from(u64::MAX)] {
        assert!(
            !of(HirExprKind::IntLiteral(value)).is_all_zero_bits(),
            "{value}"
        );
    }
}

#[test]
fn test_is_all_zero_bits_a_positive_zero_float_is_all_zero_bits() {
    assert!(of(HirExprKind::FloatLiteral(0.0)).is_all_zero_bits());
}

/// `-0.0` has its sign bit set, so it is not the pattern the allocator hands out.
#[test]
fn test_is_all_zero_bits_a_negative_zero_float_is_not() {
    assert!(!of(HirExprKind::FloatLiteral(-0.0)).is_all_zero_bits());
}

#[test]
fn test_is_all_zero_bits_a_nonzero_float_is_not() {
    assert!(!of(HirExprKind::FloatLiteral(f64::MIN_POSITIVE)).is_all_zero_bits());
}

#[test]
fn test_is_all_zero_bits_false_is_all_zero_bits_and_true_is_not() {
    assert!(of(HirExprKind::BoolLiteral(false)).is_all_zero_bits());
    assert!(!of(HirExprKind::BoolLiteral(true)).is_all_zero_bits());
}

#[test]
fn test_is_all_zero_bits_the_nul_char_is_all_zero_bits_and_a_letter_is_not() {
    assert!(of(HirExprKind::CharLiteral('\0')).is_all_zero_bits());
    assert!(!of(HirExprKind::CharLiteral('a')).is_all_zero_bits());
}

#[test]
fn test_is_all_zero_bits_the_null_literal_is_all_zero_bits() {
    assert!(of(HirExprKind::NullLiteral).is_all_zero_bits());
}

/// A string literal is a pointer to interned text, never null.
#[test]
fn test_is_all_zero_bits_a_string_literal_is_never_all_zero_bits() {
    let text = of(HirExprKind::StringLiteral(StringId::new(0)));
    assert!(!text.is_all_zero_bits());
}

#[test]
fn test_is_all_zero_bits_a_read_of_a_local_is_not_a_literal() {
    assert!(!of(HirExprKind::Local(LocalId::new(0))).is_all_zero_bits());
}
