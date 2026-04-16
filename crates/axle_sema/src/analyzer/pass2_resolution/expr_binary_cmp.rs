//! Binary comparison resolution.
//!
//! Equality (`==`, `!=`) accepts any compatible types.
//! Ordering (`<`, `<=`, `>`, `>=`) requires ordered operand types.
//! Both yield `Boolean`.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

/// Check equality operators `==` / `!=`.
pub fn check_equality(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    if !TypeChecker::are_comparable(left, right) {
        return Err(vec![SemanticError::type_mismatch(
            "Cannot compare incompatible types",
            span,
        )]);
    }
    Ok(AxleType::Boolean)
}

/// Check ordering operators `<`, `<=`, `>`, `>=`.
pub fn check_ordering(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    if !TypeChecker::is_ordered(left) || !TypeChecker::is_ordered(right) {
        return Err(vec![SemanticError::type_mismatch(
            "Comparison requires ordered types",
            span,
        )]);
    }
    Ok(AxleType::Boolean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i32_eq_i32_is_bool() {
        let r = check_equality(&AxleType::I32, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::Boolean);
    }

    #[test]
    fn i32_less_i32_is_bool() {
        let r = check_ordering(&AxleType::I32, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::Boolean);
    }

    #[test]
    fn bool_less_bool_rejected() {
        let r = check_ordering(&AxleType::Boolean, &AxleType::Boolean, Span::dummy());
        assert!(r.is_err());
    }
}
