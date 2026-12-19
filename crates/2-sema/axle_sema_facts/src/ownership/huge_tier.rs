//! The single statement of when an array allocation reaches the huge (mmap)
//! tier, read by `alloc_routing` (which stamps the tier) and by the local
//! reclaim (which refuses to free across it).
//!
//! Two readers answering this independently is a heap corruption in waiting:
//! an mmap buffer released through libc `free`. The constant payload and the
//! threshold test therefore live here once. A count that is not a
//! non-negative literal, an element of unknown size, or a product that
//! overflows `u64` has no constant payload, so it routes to libc, which is the
//! tier its release assumes.

use axle_common::limits::HUGE_PAGE_MIN_BYTES;

use axle_hir::expr::{HirExpr, HirNewArray};

/// The non-negative integer literal a count is, or `None` for a dynamic,
/// negative or non-literal count.
pub fn constant_count(count: &HirExpr) -> Option<u64> {
    count.as_int_literal().and_then(|n| u64::try_from(n).ok())
}

/// `true` when a `new T[n]` is allocated from the huge tier: a constant payload
/// at or above the floor, in a block no `realloc` grows. A grown block is the
/// old libc block resized, so its release is libc's, whatever the size.
pub fn new_array_routes_to_huge_tier(buffer: &HirNewArray) -> bool {
    buffer.supersedes.is_none()
        && constant_payload_is_huge(&buffer.count, buffer.elem.storage_size_bytes())
}

/// `count * elem_size` when both are compile-time known and the product fits
/// `u64`; `None` otherwise.
pub fn constant_payload_bytes(count: &HirExpr, elem_size: Option<u64>) -> Option<u64> {
    elem_size?.checked_mul(constant_count(count)?)
}

/// `true` when a payload of `payload_bytes` is large enough for the huge
/// (mmap) allocator.
///
/// The payload is compared, not the allocation (`payload + header`): a payload
/// at or above the threshold stays above it with the header, so the pairing
/// holds, and one within a header of it stays on libc.
pub fn payload_routes_to_huge_tier(payload_bytes: u64) -> bool {
    payload_bytes >= HUGE_PAGE_MIN_BYTES
}

/// `true` when an array of `count` elements of `elem_size` bytes is huge-tier
/// by its constant payload.
pub fn constant_payload_is_huge(count: &HirExpr, elem_size: Option<u64>) -> bool {
    constant_payload_bytes(count, elem_size).is_some_and(payload_routes_to_huge_tier)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExprKind;

    use super::*;

    const ELEMENT_BYTES: u64 = 4;

    fn count_of(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn literal(n: i128) -> HirExpr {
        count_of(HirExprKind::IntLiteral(n))
    }

    fn huge_elements() -> i128 {
        (HUGE_PAGE_MIN_BYTES / ELEMENT_BYTES) as i128
    }

    #[test]
    fn test_constant_payload_just_below_threshold_is_not_huge() {
        assert!(!constant_payload_is_huge(
            &literal(huge_elements() - 1),
            Some(ELEMENT_BYTES)
        ));
    }

    #[test]
    fn test_constant_payload_exactly_at_threshold_is_huge() {
        assert!(constant_payload_is_huge(
            &literal(huge_elements()),
            Some(ELEMENT_BYTES)
        ));
    }

    #[test]
    fn test_constant_payload_above_threshold_is_huge() {
        assert!(constant_payload_is_huge(
            &literal(huge_elements() + 1),
            Some(ELEMENT_BYTES)
        ));
    }

    #[test]
    fn test_variable_count_has_no_constant_payload() {
        let count = count_of(HirExprKind::Local(LocalId::new(0)));
        assert_eq!(constant_payload_bytes(&count, Some(ELEMENT_BYTES)), None);
        assert!(!constant_payload_is_huge(&count, Some(ELEMENT_BYTES)));
    }

    #[test]
    fn test_unknown_element_size_has_no_constant_payload() {
        assert!(!constant_payload_is_huge(&literal(huge_elements()), None));
    }

    #[test]
    fn test_negative_literal_count_is_not_huge() {
        assert!(!constant_payload_is_huge(&literal(-1), Some(ELEMENT_BYTES)));
    }

    #[test]
    fn test_overflowing_payload_is_not_huge() {
        assert!(!constant_payload_is_huge(
            &literal(i128::from(u64::MAX)),
            Some(ELEMENT_BYTES)
        ));
    }
}
