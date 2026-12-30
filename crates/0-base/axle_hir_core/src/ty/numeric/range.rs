//! The window of values an integer type holds.
//!
//! Read off [`axle_common::IntKind`], the single description of what an integer
//! type means to a value, so a literal check, a fold and a range analysis reason
//! against the same bounds.

use crate::ty::HirType;

impl HirType {
    /// The inclusive `(min, max)` of an integer type.
    ///
    /// `None` for any other type: there is no constraint to check. `Bool` and `Char`
    /// answer `None` too, because neither is an arithmetic type.
    pub fn int_range(&self) -> Option<(i128, i128)> {
        self.int_kind().map(|kind| (kind.min(), kind.max()))
    }

    /// Whether a slot of this type can hold `value`.
    ///
    /// A type that is not an integer constrains nothing, so it admits every value.
    pub fn admits_integer(&self, value: i128) -> bool {
        self.int_kind().is_none_or(|kind| kind.contains(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TypeId;

    const BYTE_MAX: i128 = 255;

    #[test]
    fn test_int_range_follows_the_width_and_the_sign() {
        assert_eq!(HirType::I8.int_range(), Some((-128, 127)));
        assert_eq!(HirType::U8.int_range(), Some((0, BYTE_MAX)));
        assert_eq!(
            HirType::I64.int_range(),
            Some((i128::from(i64::MIN), i128::from(i64::MAX)))
        );
    }

    #[test]
    fn test_int_range_of_a_type_without_arithmetic_is_none() {
        for ty in [HirType::Bool, HirType::Char, HirType::F64, HirType::String] {
            assert_eq!(ty.int_range(), None, "{ty:?}");
        }
    }

    /// Every width, on both sides of both ends: a `u8` slot that admitted `-1` would
    /// store the byte `255` and call it `-1`.
    #[test]
    fn test_admits_integer_stops_exactly_at_both_ends() {
        let types = [
            HirType::I8,
            HirType::I16,
            HirType::I32,
            HirType::I64,
            HirType::U8,
            HirType::U16,
            HirType::U32,
            HirType::U64,
        ];
        for ty in types {
            let (min, max) = ty.int_range().expect("an integer type has a range");
            assert!(ty.admits_integer(min) && ty.admits_integer(max), "{ty:?}");
            assert!(!ty.admits_integer(min - 1), "{ty:?}");
            assert!(!ty.admits_integer(max + 1), "{ty:?}");
        }
    }

    #[test]
    fn test_admits_integer_does_not_constrain_a_type_that_is_not_an_integer() {
        for ty in [HirType::Bool, HirType::F64, HirType::User(TypeId::new(3))] {
            assert!(ty.admits_integer(i128::from(i64::MIN)), "{ty:?}");
        }
    }
}
