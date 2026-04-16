//! Binary logical resolution: `&&`, `||`.
//!
//! Both operands must normalize to `Boolean`. Result is `Boolean`.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

/// Check `&&` / `||`: both operands must be boolean.
pub fn check(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    let left_norm = TypeChecker::normalize(left);
    let right_norm = TypeChecker::normalize(right);

    if left_norm != AxleType::Boolean || right_norm != AxleType::Boolean {
        return Err(vec![SemanticError::type_mismatch(
            "Logical operator requires bool types",
            span,
        )]);
    }
    Ok(AxleType::Boolean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_and_bool_ok() {
        let r = check(&AxleType::Boolean, &AxleType::Boolean, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::Boolean);
    }

    #[test]
    fn i32_and_bool_rejected() {
        let r = check(&AxleType::I32, &AxleType::Boolean, Span::dummy());
        assert!(r.is_err());
    }
}
