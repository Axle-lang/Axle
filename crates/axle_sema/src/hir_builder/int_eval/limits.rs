//! Inclusive value range for each signed integer HIR type.
//!
//! Pulled out as its own file so a future pass that needs the
//! same table (e.g. cast validation, attribute parsing) can import
//! the helper without dragging in the rest of `int_eval`.

use axle_hir::HirType;

/// Inclusive `[min, max]` range for a signed integer type.
/// Returns `None` for non-integer or unsupported types — callers
/// should treat that as "no constraint to check".
pub(crate) fn signed_range_of(ty: &HirType) -> Option<(i64, i64)> {
    match ty {
        HirType::I8 => Some((i8::MIN as i64, i8::MAX as i64)),
        HirType::I16 => Some((i16::MIN as i64, i16::MAX as i64)),
        HirType::I32 => Some((i32::MIN as i64, i32::MAX as i64)),
        HirType::I64 => Some((i64::MIN, i64::MAX)),
        // Non-integer / non-ranged types carry no signed bound.
        // Enumerated (not `_`) so a new `HirType` variant breaks this
        // table at compile time instead of silently defaulting to
        // "no constraint" — the anti-drift guard that CONV-003/028 give
        // for free in axle_hir's `classify.rs`, applied by hand here
        // because this crate does not opt into `wildcard_enum_match_arm`.
        HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

/// `true` iff `value` fits in the inclusive range of `ty`.
/// Non-integer / unsupported types pass through (no constraint).
pub(crate) fn fits(value: i64, ty: &HirType) -> bool {
    signed_range_of(ty).is_none_or(|(lo, hi)| value >= lo && value <= hi)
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
        assert!(!fits(i16::MAX as i64 + 1, &HirType::I16));
        assert!(!fits(i16::MIN as i64 - 1, &HirType::I16));
        assert!(!fits(i32::MAX as i64 + 1, &HirType::I32));
        assert!(!fits(i32::MIN as i64 - 1, &HirType::I32));
    }

    #[test]
    fn test_fits_accepts_boundary_for_each_width() {
        assert!(fits(i16::MAX as i64, &HirType::I16));
        assert!(fits(i32::MIN as i64, &HirType::I32));
        assert!(fits(i64::MAX, &HirType::I64));
        assert!(fits(i64::MIN, &HirType::I64));
    }

    #[test]
    fn test_fits_passes_through_composite_non_int() {
        // A pointer / user type carries no range → no constraint.
        assert!(fits(i64::MAX, &HirType::User(axle_hir::TypeId::new(3))));
        assert!(fits(i64::MIN, &HirType::F64));
    }
}
