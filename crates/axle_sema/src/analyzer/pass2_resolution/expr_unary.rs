//! Unary expression resolution: `!`, `-`, `~`.
//!
//! - `LogicalNot (!)` requires `Boolean` (or `Inferred`), yields `Boolean`.
//! - `Negate (-)`     requires numeric, yields the operand type.
//! - `BitNot (~)`     requires integer, yields the operand type.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span, UnaryOp};

/// Resolve the type of a unary expression from its operator and operand type.
pub fn check(
    op: &UnaryOp,
    operand_type: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    match op {
        UnaryOp::LogicalNot => {
            let normalized = TypeChecker::normalize(operand_type);
            if normalized != AxleType::Boolean && normalized != AxleType::Inferred {
                return Err(vec![SemanticError::type_mismatch(
                    "Logical not requires bool type",
                    span,
                )]);
            }
            Ok(AxleType::Boolean)
        }
        UnaryOp::Negate => {
            if !TypeChecker::is_numeric(operand_type) {
                return Err(vec![SemanticError::type_mismatch(
                    "Negation requires numeric type",
                    span,
                )]);
            }
            Ok(operand_type.clone())
        }
        UnaryOp::BitNot => {
            if !TypeChecker::is_integer(operand_type) {
                return Err(vec![SemanticError::type_mismatch(
                    "Bitwise not requires integer type",
                    span,
                )]);
            }
            Ok(operand_type.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_bool_is_bool() {
        assert_eq!(
            check(&UnaryOp::LogicalNot, &AxleType::Boolean, Span::dummy()).unwrap(),
            AxleType::Boolean
        );
    }

    #[test]
    fn not_i32_rejected() {
        assert!(check(&UnaryOp::LogicalNot, &AxleType::I32, Span::dummy()).is_err());
    }

    #[test]
    fn negate_i32_is_i32() {
        assert_eq!(
            check(&UnaryOp::Negate, &AxleType::I32, Span::dummy()).unwrap(),
            AxleType::I32
        );
    }

    #[test]
    fn negate_bool_rejected() {
        assert!(check(&UnaryOp::Negate, &AxleType::Boolean, Span::dummy()).is_err());
    }

    #[test]
    fn bitnot_i32_is_i32() {
        assert_eq!(
            check(&UnaryOp::BitNot, &AxleType::I32, Span::dummy()).unwrap(),
            AxleType::I32
        );
    }

    #[test]
    fn bitnot_f64_rejected() {
        assert!(check(&UnaryOp::BitNot, &AxleType::F64, Span::dummy()).is_err());
    }
}
