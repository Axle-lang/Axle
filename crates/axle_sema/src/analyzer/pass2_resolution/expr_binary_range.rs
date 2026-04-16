//! Binary range resolution: `..`, `..=`.
//!
//! Result type is `Range<T>` where T is the element type — driven by
//! the left operand's type when it is numeric. Numeric promotion
//! ensures `0..10` types as `Range<i32>` and `0..10i64` as `Range<i64>`.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

/// Check a range operator and return `Range<T>`.
pub fn check(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    let left_ok = TypeChecker::is_numeric(left) || matches!(left, AxleType::Inferred);
    let right_ok = TypeChecker::is_numeric(right) || matches!(right, AxleType::Inferred);
    if !left_ok || !right_ok {
        return Err(vec![SemanticError::type_mismatch(
            "Range operator requires numeric bounds",
            span,
        )]);
    }
    // Pick the promoted element type; fall back to i32 when both are
    // Inferred (shouldn't happen in practice, defensive).
    let element_ty = match (left, right) {
        (AxleType::Inferred, r) if !matches!(r, AxleType::Inferred) => r.clone(),
        (l, AxleType::Inferred) if !matches!(l, AxleType::Inferred) => l.clone(),
        (AxleType::Inferred, AxleType::Inferred) => AxleType::I32,
        _ => TypeChecker::promote_numeric(left, right),
    };
    Ok(AxleType::Range(Box::new(element_ty)))
}
