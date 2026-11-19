//! The one door onto what sema proved about an array allocation's element count.
//!
//! Two expression kinds allocate an array from a run-time count: `new T[n]` and
//! the headered `T[n](v)`. Each carries the same two guards in codegen (the
//! sign test and the size-overflow trap), so each carries the same
//! [`ArrayCountProof`].
//!
//! Two passes write it, in schedule order. `hir_analyses::alloc_routing` seeds a
//! `new T[n]`'s sign guard from the count's shape (only a non-negative literal
//! drops it); `hir_analyses::array_count_check_downgrade` then concludes the
//! proof from `range`'s intervals through [`HirExprKind::set_array_count_proof`].
//! That door only ever removes a sign guard, so a later proof cannot put back a
//! guard an earlier one discharged, nor the reverse be undone by order.
//!
//! Entry: any expression kind. Exit: [`None`] / a no-op for every kind that does
//! not allocate from a count.

use super::{HirExpr, HirExprKind};
use crate::program::ArrayCountProof;

impl HirExprKind {
    /// The element-count expression of a counted array allocation, or `None` for
    /// any other expression.
    pub fn array_count(&self) -> Option<&HirExpr> {
        if let HirExprKind::NewArray(array) = self {
            return Some(&array.count);
        }
        if let HirExprKind::ArrayRepeat { count, .. } = self {
            return Some(count);
        }
        None
    }

    /// What the allocation currently records about its count, or `None` for an
    /// expression that is not a counted array allocation.
    pub fn array_count_proof(&self) -> Option<ArrayCountProof> {
        self.count_proof_slot().copied()
    }

    /// Conclude what is known about the allocation's count (CONV-040). The sign
    /// guard only moves toward [`ArrayCountCheck::None`]: a proof that cannot
    /// discharge it leaves whatever the allocation already records. A kind that
    /// allocates from no count is left untouched.
    ///
    /// [`ArrayCountCheck::None`]: crate::ArrayCountCheck::None
    pub fn set_array_count_proof(&mut self, proof: ArrayCountProof) {
        if let Some(slot) = self.count_proof_slot_mut() {
            *slot = slot.concluded_by(proof);
        }
    }

    /// The one proof both counted allocations hold.
    fn count_proof_slot(&self) -> Option<&ArrayCountProof> {
        if let HirExprKind::NewArray(array) = self {
            return Some(&*array.count_proof);
        }
        if let HirExprKind::ArrayRepeat { count_proof, .. } = self {
            return Some(&**count_proof);
        }
        None
    }

    fn count_proof_slot_mut(&mut self) -> Option<&mut ArrayCountProof> {
        if let HirExprKind::NewArray(array) = self {
            return Some(&mut *array.count_proof);
        }
        if let HirExprKind::ArrayRepeat { count_proof, .. } = self {
            return Some(&mut **count_proof);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::program::ArrayCountCheck;

    #[test]
    fn test_discharged_by_never_puts_a_guard_back() {
        let discharged = ArrayCountCheck::None;
        let guarded = ArrayCountCheck::RequireNonNegative;
        assert_eq!(discharged.discharged_by(guarded), ArrayCountCheck::None);
        assert_eq!(guarded.discharged_by(discharged), ArrayCountCheck::None);
        assert_eq!(guarded.discharged_by(guarded), guarded);
    }
}
