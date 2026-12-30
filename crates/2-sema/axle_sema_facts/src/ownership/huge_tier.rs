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

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};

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
    elem_size?.checked_mul(count.constant_count()?)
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

/// `true` when `expr` allocates a buffer the huge tier serves, by its constant
/// payload.
///
/// A local's release plan fixes the tier at the local's first allocation, so a
/// store across the threshold would free a mapped buffer through `libc`: such a
/// local is not reclaimed at all. A field's release reads the buffer's header
/// and needs no such gate.
pub fn is_huge_tier_alloc(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::NewArray(m) => new_array_routes_to_huge_tier(m),
        // A headered repeat is always the libc heap: the router never sends it
        // to the huge tier, so the reclaim must not refuse its free.
        HirExprKind::ArrayRepeat {
            value,
            count,
            headered,
            ..
        } => !*headered && constant_payload_is_huge(count, value.ty.storage_size_bytes()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, HirAllocStrategy};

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

    fn new_array(count: HirExpr) -> HirExpr {
        let buffer = HirNewArray {
            elem: HirType::I32,
            count: Box::new(count),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: Default::default(),
        };
        count_of(HirExprKind::NewArray(buffer))
    }

    #[test]
    fn test_only_an_array_of_a_constant_huge_payload_is_a_huge_tier_alloc() {
        assert!(is_huge_tier_alloc(&new_array(literal(huge_elements()))));

        let small = new_array(literal(4));
        let dynamic = new_array(count_of(HirExprKind::Local(LocalId::new(0))));
        let no_block = count_of(HirExprKind::ArrayInit(vec![]));
        for served_by_libc in [small, dynamic, no_block] {
            assert!(!is_huge_tier_alloc(&served_by_libc));
        }
    }
}
