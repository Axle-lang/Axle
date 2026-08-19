//! Inclusive value range for each integer HIR type.
//!
//! Both functions are one line over [`axle_common::IntKind`], the single
//! description of what an integer type means to a value. They keep their names
//! because the call sites read as range questions, and they keep their `None`
//! contract — a non-integer carries no constraint to check.

use axle_hir::HirType;

/// Inclusive `[min, max]` range of an integer type.
///
/// `None` for non-integer types — callers treat that as "no constraint to
/// check". `Bool` and `Char` answer `None` deliberately: they are not
/// arithmetic types, and a literal is never lowered into one through this path.
pub(crate) fn signed_range_of(ty: &HirType) -> Option<(i128, i128)> {
    ty.int_kind().map(|k| (k.min(), k.max()))
}

/// `true` iff `value` fits in the inclusive range of `ty`.
///
/// Non-integer / unsupported types pass through (no constraint). The check is
/// [`axle_common::IntKind::contains`], so the answer here and the window every
/// other phase reasons against cannot come apart.
pub(crate) fn fits(value: i128, ty: &HirType) -> bool {
    ty.int_kind().is_none_or(|k| k.contains(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i8_range_matches_rust_i8() {
        assert_eq!(signed_range_of(&HirType::I8), Some((-128, 127)));
    }

    #[test]
    fn fits_accepts_in_range() {
        assert!(fits(100, &HirType::I8));
        assert!(fits(-128, &HirType::I8));
        assert!(fits(127, &HirType::I8));
    }

    #[test]
    fn fits_rejects_overflow() {
        assert!(!fits(200, &HirType::I8));
        assert!(!fits(-129, &HirType::I8));
    }

    #[test]
    fn fits_passes_through_non_int() {
        // Bool isn't a sized int — no constraint, returns true.
        assert!(fits(99999, &HirType::Bool));
    }

    #[test]
    fn test_signed_range_of_every_int_width_has_a_range() {
        for t in [HirType::I8, HirType::I16, HirType::I32, HirType::I64] {
            assert!(
                signed_range_of(&t).is_some(),
                "signed integer {t:?} must carry a range — a None here is the \
                 silent-drift bug the enumerated match guards against"
            );
        }
    }

    #[test]
    fn test_fits_rejects_overflow_for_each_width() {
        assert!(!fits(i16::MAX as i128 + 1, &HirType::I16));
        assert!(!fits(i16::MIN as i128 - 1, &HirType::I16));
        assert!(!fits(i32::MAX as i128 + 1, &HirType::I32));
        assert!(!fits(i32::MIN as i128 - 1, &HirType::I32));
    }

    #[test]
    fn test_fits_accepts_boundary_for_each_width() {
        assert!(fits(i16::MAX as i128, &HirType::I16));
        assert!(fits(i32::MIN as i128, &HirType::I32));
        assert!(fits(i128::from(i64::MAX), &HirType::I64));
        assert!(fits(i128::from(i64::MIN), &HirType::I64));
    }

    #[test]
    fn test_fits_passes_through_composite_non_int() {
        // A pointer / user type carries no range → no constraint.
        assert!(fits(
            i128::from(i64::MAX),
            &HirType::User(axle_hir::TypeId::new(3))
        ));
        assert!(fits(i128::from(i64::MIN), &HirType::F64));
    }
}
