//! Inclusive value range for each signed integer HIR type.
//!
//! Pulled out as its own file so a future pass that needs the
//! same table (e.g. cast validation, attribute parsing) can import
//! the helper without dragging in the rest of `int_eval`.

use axle_hir::HirType;

/// Inclusive `[min, max]` range for a signed integer type.
/// Returns `None` for non-integer or unsupported types — callers
/// should treat that as "no constraint to check".
pub fn signed_range_of(ty: &HirType) -> Option<(i64, i64)> {
    Some(match ty {
        HirType::I8 => (i8::MIN as i64, i8::MAX as i64),
        HirType::I16 => (i16::MIN as i64, i16::MAX as i64),
        HirType::I32 => (i32::MIN as i64, i32::MAX as i64),
        HirType::I64 => (i64::MIN, i64::MAX),
        _ => return None,
    })
}

/// `true` iff `value` fits in the inclusive range of `ty`.
/// Convenience for callers that only care about the boolean
/// outcome — equivalent to
/// `signed_range_of(ty).map_or(true, |(lo, hi)| value >= lo && value <= hi)`.
pub fn fits(value: i64, ty: &HirType) -> bool {
    signed_range_of(ty).map_or(true, |(lo, hi)| value >= lo && value <= hi)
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
}
