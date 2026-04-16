//! Binary arithmetic resolution: `-`, `*`, `/`, `%` and numeric `+`.
//!
//! This module handles arithmetic operators when both operands are numeric.
//! The `+` dispatch between arithmetic and string-concat is decided by the
//! caller (see [`expr_string_concat`](super::expr_string_concat)): if either
//! operand is a string, concat wins; otherwise we land here.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

/// Check an arithmetic binary op (`-`, `*`, `/`, `%`, or numeric `+`) and
/// return the result type.
///
/// Promotion follows [`TypeChecker::promote_numeric`]. An `Inferred` operand
/// yields to the other side's concrete type.
pub fn check(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    let left_is_numeric = TypeChecker::is_numeric(left) || matches!(left, AxleType::Inferred);
    let right_is_numeric =
        TypeChecker::is_numeric(right) || matches!(right, AxleType::Inferred);
    if !left_is_numeric || !right_is_numeric {
        return Err(vec![SemanticError::type_mismatch(
            "Arithmetic operator requires numeric types",
            span,
        )]);
    }
    if matches!(left, AxleType::Inferred) {
        return Ok(right.clone());
    }
    if matches!(right, AxleType::Inferred) {
        return Ok(left.clone());
    }
    Ok(TypeChecker::promote_numeric(left, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i32_plus_i32_is_i32() {
        let r = check(&AxleType::I32, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::I32);
    }

    #[test]
    fn i32_plus_f64_promotes_to_f64() {
        let r = check(&AxleType::I32, &AxleType::F64, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::F64);
    }

    #[test]
    fn string_operand_rejected() {
        let r = check(&AxleType::String, &AxleType::I32, Span::dummy());
        assert!(r.is_err());
    }

    #[test]
    fn inferred_yields_to_concrete() {
        let r = check(&AxleType::Inferred, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::I32);
    }
}
