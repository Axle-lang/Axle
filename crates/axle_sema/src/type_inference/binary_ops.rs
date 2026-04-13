//! Binary operator type checking.
//!
//! Pure stateless functions for validating operator type compatibility.
//! Used by both Pass 2 (type checking) and Pass 3 (type inference).

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, BinaryOp, Span};

/// Check binary operator compatibility and return result type.
pub fn check_binary_op(
    left: &AxleType,
    op: &BinaryOp,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    match op {
        BinaryOp::Add => check_arithmetic_op(left, right, span),
        BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            check_other_arithmetic_op(left, right, span)
        }
        BinaryOp::Eq | BinaryOp::NotEq => check_equality_op(left, right, span),
        BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
            check_comparison_op(left, right, span)
        }
        BinaryOp::And | BinaryOp::Or => check_logical_op(left, right, span),
        _ => Ok(AxleType::Inferred),
    }
}

fn check_arithmetic_op(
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
    // Numeric addition (allow Inferred since it can be any type)
    let left_is_numeric =
        TypeChecker::is_numeric(&left_norm) || matches!(left_norm, AxleType::Inferred);
    let right_is_numeric =
        TypeChecker::is_numeric(&right_norm) || matches!(right_norm, AxleType::Inferred);
    if left_is_numeric && right_is_numeric {
        // Prefer the non-inferred type
        if matches!(left_norm, AxleType::Inferred) {
            return Ok(right_norm);
        }
        if matches!(right_norm, AxleType::Inferred) {
            return Ok(left_norm);
        }
        return Ok(TypeChecker::promote_numeric(&left_norm, &right_norm));
    }
    Err(vec![SemanticError::type_mismatch(
        "Arithmetic operator requires numeric or string types",
        span,
    )])
}

fn check_other_arithmetic_op(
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
    // Prefer the non-inferred type
    if matches!(left, AxleType::Inferred) {
        return Ok(right.clone());
    }
    if matches!(right, AxleType::Inferred) {
        return Ok(left.clone());
    }
    Ok(TypeChecker::promote_numeric(left, right))
}

fn check_equality_op(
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

fn check_comparison_op(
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

fn check_logical_op(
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
