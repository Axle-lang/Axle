//! String concatenation and string-related operations.
//!
//! Handles the '+' operator for string concatenation (overloaded from addition).
//! Supports:
//! - String + String → String
//! - String + Numeric → String (auto-cast)
//! - Numeric + String → String (auto-cast)

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

/// Check the '+' operator: arithmetic addition or string concatenation (overloaded).
///
/// The '+' operator is overloaded in Axle to support four cases:
/// 1. String + String → String (explicit concatenation)
/// 2. String + Numeric → String (auto-cast numeric to string and concatenate)
/// 3. Numeric + String → String (auto-cast numeric to string and concatenate)
/// 4. Numeric + Numeric → Numeric (arithmetic addition with type promotion)
pub fn check_add_op(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    let left_norm = TypeChecker::normalize(left);
    let right_norm = TypeChecker::normalize(right);

    // String + String = concatenation
    if left_norm == AxleType::String && right_norm == AxleType::String {
        return Ok(AxleType::String);
    }

    let left_is_string = left_norm == AxleType::String;
    let right_is_string = right_norm == AxleType::String;
    let left_is_numeric =
        TypeChecker::is_numeric(&left_norm) || matches!(left_norm, AxleType::Inferred);
    let right_is_numeric =
        TypeChecker::is_numeric(&right_norm) || matches!(right_norm, AxleType::Inferred);

    // String + Numeric or Numeric + String = string concatenation (auto-cast numeric to string)
    if (left_is_string && right_is_numeric) || (left_is_numeric && right_is_string) {
        return Ok(AxleType::String);
    }

    // Numeric + Numeric = arithmetic addition
    if left_is_numeric && right_is_numeric {
        return check_numeric_add(&left_norm, &right_norm);
    }

    Err(vec![SemanticError::type_mismatch(
        "'+' operator requires String, Number, or compatible types (String+Number auto-casts to String)",
        span,
    )])
}

/// Helper: check numeric addition with type promotion.
fn check_numeric_add(left: &AxleType, right: &AxleType) -> SemanticResult<AxleType> {
    // Prefer the non-inferred type
    if matches!(left, AxleType::Inferred) {
        return Ok(right.clone());
    }
    if matches!(right, AxleType::Inferred) {
        return Ok(left.clone());
    }
    Ok(TypeChecker::promote_numeric(left, right))
}
