//! Tests for `HirExpr::is_exact_in_single_precision`: a float literal that an `f32`
//! holds without rounding, and nothing else.

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};

const HALF: f64 = 0.5;
const TENTH: f64 = 0.1;
const SINGLE_OVERFLOW: f64 = 1.0e300;
const FIRST_ODD_INTEGER_LOST: f64 = 16_777_217.0;
const LAST_EXACT_INTEGER: f64 = 16_777_216.0;

fn float(value: f64) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::FloatLiteral(value),
    )
}

#[test]
fn test_is_exact_in_single_precision_a_half_is_exact() {
    assert!(float(HALF).is_exact_in_single_precision());
}

#[test]
fn test_is_exact_in_single_precision_a_tenth_is_rounded() {
    assert!(!float(TENTH).is_exact_in_single_precision());
}

/// The smallest positive subnormal of `f32` is a power of two, so it is exact.
#[test]
fn test_is_exact_in_single_precision_the_smallest_subnormal_is_exact() {
    let smallest = f64::from(f32::from_bits(1));
    assert!(float(smallest).is_exact_in_single_precision());
}

#[test]
fn test_is_exact_in_single_precision_a_value_past_the_single_range_is_not() {
    assert!(!float(SINGLE_OVERFLOW).is_exact_in_single_precision());
    assert!(!float(f64::MAX).is_exact_in_single_precision());
}

#[test]
fn test_is_exact_in_single_precision_negative_zero_keeps_its_sign_and_is_exact() {
    assert!(float(-0.0).is_exact_in_single_precision());
}

/// `NaN` never compares equal to itself, so the round trip is never taken as exact.
#[test]
fn test_is_exact_in_single_precision_nan_is_not_exact() {
    assert!(!float(f64::NAN).is_exact_in_single_precision());
}

#[test]
fn test_is_exact_in_single_precision_the_integer_range_edge_is_exact_only_below_it() {
    assert!(float(LAST_EXACT_INTEGER).is_exact_in_single_precision());
    assert!(!float(FIRST_ODD_INTEGER_LOST).is_exact_in_single_precision());
}

#[test]
fn test_is_exact_in_single_precision_an_integer_literal_is_not_a_float() {
    let integer = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(1),
    );
    assert!(!integer.is_exact_in_single_precision());
}
