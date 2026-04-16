//! Literal expression type resolution.
//!
//! Handles: `IntLiteral`, `FloatLiteral`, `StringLiteral`,
//! `StringInterpolation`, `CharLiteral`, `BoolLiteral`, `NullLiteral`.
//!
//! These are pure — they depend only on the literal value, never on
//! the surrounding context or symbol table.

use axle_ast::AxleType;

/// Type of an `IntLiteral`: always `i32` in Axle.
#[inline]
pub fn int_literal() -> AxleType {
    AxleType::I32
}

/// Type of a `FloatLiteral`: always `f64` in Axle.
#[inline]
pub fn float_literal() -> AxleType {
    AxleType::F64
}

/// Type of a `StringLiteral` or `StringInterpolation`: `String`.
#[inline]
pub fn string_literal() -> AxleType {
    AxleType::String
}

/// Type of a `CharLiteral`: `Char`.
#[inline]
pub fn char_literal() -> AxleType {
    AxleType::Char
}

/// Type of a `BoolLiteral`: `Boolean`.
#[inline]
pub fn bool_literal() -> AxleType {
    AxleType::Boolean
}

/// Type of a `NullLiteral`: `Nullable(Inferred)` — the inner type is
/// resolved contextually (assignment target, function parameter, …).
#[inline]
pub fn null_literal() -> AxleType {
    AxleType::Nullable(Box::new(AxleType::Inferred))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_literal_is_i32() {
        assert_eq!(int_literal(), AxleType::I32);
    }

    #[test]
    fn float_literal_is_f64() {
        assert_eq!(float_literal(), AxleType::F64);
    }

    #[test]
    fn string_literal_is_string() {
        assert_eq!(string_literal(), AxleType::String);
    }

    #[test]
    fn char_literal_is_char() {
        assert_eq!(char_literal(), AxleType::Char);
    }

    #[test]
    fn bool_literal_is_boolean() {
        assert_eq!(bool_literal(), AxleType::Boolean);
    }

    #[test]
    fn null_literal_is_nullable_inferred() {
        assert_eq!(
            null_literal(),
            AxleType::Nullable(Box::new(AxleType::Inferred))
        );
    }
}
