//! String concatenation resolution for the `+` operator.
//!
//! Axle overloads `+` with these flavours:
//!   1. `String + String`             → `String`
//!   2. `String + Stringifiable`      → `String` (auto-cast via runtime)
//!   3. `Stringifiable + String`      → `String` (auto-cast via runtime)
//!   4. `Numeric + Numeric`           → numeric (arithmetic, delegated)
//!
//! A "stringifiable" operand is any type the runtime knows how to
//! render: numerics, `boolean`, `char`. Composite and class types are
//! not (yet) stringifiable automatically — pass them through an
//! explicit user-defined `toString()` when it lands.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Span};

use super::expr_binary_arith;

/// Check the `+` operator with overload dispatch.
pub fn check(
    left: &AxleType,
    right: &AxleType,
    span: Span,
) -> SemanticResult<AxleType> {
    let left_norm = TypeChecker::normalize(left);
    let right_norm = TypeChecker::normalize(right);

    if left_norm == AxleType::String && right_norm == AxleType::String {
        return Ok(AxleType::String);
    }

    let left_is_string = left_norm == AxleType::String;
    let right_is_string = right_norm == AxleType::String;

    // String + stringifiable → String. The runtime knows how to
    // render the non-String side.
    if (left_is_string && is_stringifiable(&right_norm))
        || (right_is_string && is_stringifiable(&left_norm))
    {
        return Ok(AxleType::String);
    }

    let left_is_numeric =
        TypeChecker::is_numeric(&left_norm) || matches!(left_norm, AxleType::Inferred);
    let right_is_numeric =
        TypeChecker::is_numeric(&right_norm) || matches!(right_norm, AxleType::Inferred);

    if left_is_numeric && right_is_numeric {
        return expr_binary_arith::check(&left_norm, &right_norm, span);
    }

    Err(vec![SemanticError::type_mismatch(
        "'+' operator requires String, Number, or compatible types \
         (String + stringifiable auto-casts to String)",
        span,
    )])
}

/// Types the runtime can convert to String when they appear opposite
/// a String in a `+` expression.
fn is_stringifiable(ty: &AxleType) -> bool {
    TypeChecker::is_numeric(ty)
        || matches!(
            ty,
            AxleType::Boolean | AxleType::Char | AxleType::Inferred
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_plus_string() {
        let r = check(&AxleType::String, &AxleType::String, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::String);
    }

    #[test]
    fn string_plus_i32_auto_casts() {
        let r = check(&AxleType::String, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::String);
    }

    #[test]
    fn i32_plus_string_auto_casts() {
        let r = check(&AxleType::I32, &AxleType::String, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::String);
    }

    #[test]
    fn i32_plus_i32_delegates_to_arith() {
        let r = check(&AxleType::I32, &AxleType::I32, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::I32);
    }

    #[test]
    fn bool_plus_bool_rejected() {
        let r = check(&AxleType::Boolean, &AxleType::Boolean, Span::dummy());
        assert!(r.is_err());
    }

    #[test]
    fn string_plus_bool_auto_casts() {
        let r = check(&AxleType::String, &AxleType::Boolean, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::String);
    }

    #[test]
    fn string_plus_char_auto_casts() {
        let r = check(&AxleType::String, &AxleType::Char, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::String);
    }

    #[test]
    fn char_plus_string_auto_casts() {
        let r = check(&AxleType::Char, &AxleType::String, Span::dummy()).unwrap();
        assert_eq!(r, AxleType::String);
    }
}
