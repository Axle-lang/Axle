//! Binary operator type checking (arithmetic and bitwise operations).
//!
//! Pure stateless functions for validating operator type compatibility.
//! Used by both Pass 2 (type checking) and Pass 3 (type inference).
//!
//! This module handles:
//! - Arithmetic operators: -, *, /, %
//! - Bitwise operators: &, |, ^, <<, >>
//! - Range operators: .., ..=
//! - Comparison and equality operators
//! - Logical operators: &&, ||
//!
//! Note: The `+` operator is dispatched at the caller level (`type_infer.rs`),
//! where operand types are known. This function does NOT handle `BinaryOp::Add`.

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
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            check_numeric_arithmetic_op(left, right, span)
        }
        BinaryOp::Eq | BinaryOp::NotEq => check_equality_op(left, right, span),
        BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
            check_comparison_op(left, right, span)
        }
        BinaryOp::And | BinaryOp::Or => check_logical_op(left, right, span),
        BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::ShiftLeft | BinaryOp::ShiftRight => {
            check_bitwise_op(left, right, span)
        }
        BinaryOp::Range | BinaryOp::RangeInclusive => {
            check_range_op(left, right, span)
        }
    }
}

/// Check numeric-only operators: -, *, /, %
fn check_numeric_arithmetic_op(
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

/// Check bitwise operators: &, |, ^, <<, >>
fn check_bitwise_op(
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

    // Prefer the non-inferred type
    if matches!(left, AxleType::Inferred) {
        return Ok(right.clone());
    }
    if matches!(right, AxleType::Inferred) {
        return Ok(left.clone());
    }
    // Bitwise ops preserve the type of the operands
    Ok(TypeChecker::promote_numeric(left, right))
}

/// Check range operators: .., ..=
fn check_range_op(
    _left: &AxleType,
    _right: &AxleType,
    _span: Span,
) -> SemanticResult<AxleType> {
    // TODO: Implement AxleType::Range once type system supports it
    // For now, ranges are treated as Inferred and handled by loop codegen
    Ok(AxleType::Inferred)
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
