//! Binary bitwise resolution: `&`, `|`, `^`, `<<`, `>>`.
//!
//! Both operands must be integer types (or `Inferred`). Result type follows
//! numeric promotion.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

/// Check a bitwise operator and return the result type.
pub fn check(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    let left_is_integer = TypeChecker::is_integer(left) || matches!(left, AxleType::Inferred);
    let right_is_integer = TypeChecker::is_integer(right) || matches!(right, AxleType::Inferred);

    if !left_is_integer || !right_is_integer {
        return Err(vec![SemanticError::type_mismatch(
            "Bitwise operator requires integer types",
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
    fn i32_bitand_i32_is_i32() {
        let r = check(&AxleType::I32, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::I32);
    }

    #[test]
    fn float_operand_rejected() {
        let r = check(&AxleType::F64, &AxleType::I32, Span::dummy());
        assert!(r.is_err());
    }
}
