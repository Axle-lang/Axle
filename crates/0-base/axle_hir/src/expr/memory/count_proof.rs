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
//! Both doors conclude through [`ArrayCountProof::concluded_by`], which only
//! ever removes a sign guard and only ever tightens a ceiling, so a later write
//! cannot put back a guard an earlier one discharged, nor loosen a bound an
//! earlier one proved, whatever order they run in.
//!
//! Entry: any expression kind. Exit: [`None`] / a no-op for every kind that does
//! not allocate from a count.

use axle_hir_core::verdict::ArrayCountProof;

use crate::expr::{HirExpr, HirExprKind};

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
    /// guard only moves toward [`ArrayCountCheck::None`] and the ceiling only
    /// tightens: a proof that adds nothing leaves whatever the allocation
    /// already records. A kind that allocates from no count is left untouched.
    ///
    /// [`ArrayCountCheck::None`]: axle_hir_core::verdict::ArrayCountCheck::None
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
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, CountCeiling};

    use crate::expr::{HirExpr, HirExprKind, HirNewArray};

    /// The ceiling the first proof establishes.
    const FIRST_CEILING: u64 = 64;
    /// A tighter ceiling a later proof establishes.
    const TIGHTER_CEILING: u64 = 16;

    fn new_array() -> HirNewArray {
        HirNewArray {
            elem: HirType::I64,
            count: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                HirExprKind::IntLiteral(1),
            )),
            strategy: Default::default(),
            count_proof: Box::default(),
            data_init: Default::default(),
            supersedes: None,
            confinement: Default::default(),
        }
    }

    /// The seeding door obeys the rule every write to the proof obeys: a sign
    /// guard once discharged is not put back by a later seed.
    #[test]
    fn test_set_count_check_never_rearms_a_discharged_guard() {
        let mut array = new_array();
        array.set_count_check(ArrayCountCheck::None);
        array.set_count_check(ArrayCountCheck::RequireNonNegative);
        assert_eq!(array.count_proof.check, ArrayCountCheck::None);
    }

    /// A seed leaves a ceiling already proven where it is.
    #[test]
    fn test_set_count_check_keeps_the_ceiling() {
        let mut array = HirNewArray {
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::RequireNonNegative,
                ceiling: CountCeiling::AtMost(FIRST_CEILING),
            }),
            ..new_array()
        };
        array.set_count_check(ArrayCountCheck::None);
        assert_eq!(
            array.count_proof.ceiling,
            CountCeiling::AtMost(FIRST_CEILING)
        );
    }

    /// Both halves only tighten: a later unproven ceiling keeps the proven one,
    /// and two ceilings keep the smaller, since both bound the same count.
    #[test]
    fn test_count_proof_ceiling_only_tightens() {
        let proven = ArrayCountProof {
            check: ArrayCountCheck::RequireNonNegative,
            ceiling: CountCeiling::AtMost(FIRST_CEILING),
        };
        let unproven = ArrayCountProof::default();
        let tighter = ArrayCountProof {
            check: ArrayCountCheck::RequireNonNegative,
            ceiling: CountCeiling::AtMost(TIGHTER_CEILING),
        };
        assert_eq!(proven.concluded_by(unproven).ceiling, proven.ceiling);
        assert_eq!(unproven.concluded_by(proven).ceiling, proven.ceiling);
        assert_eq!(proven.concluded_by(tighter).ceiling, tighter.ceiling);
        assert_eq!(tighter.concluded_by(proven).ceiling, tighter.ceiling);
    }

    #[test]
    fn test_discharged_by_never_puts_a_guard_back() {
        let discharged = ArrayCountCheck::None;
        let guarded = ArrayCountCheck::RequireNonNegative;
        assert_eq!(discharged.discharged_by(guarded), ArrayCountCheck::None);
        assert_eq!(guarded.discharged_by(discharged), ArrayCountCheck::None);
        assert_eq!(guarded.discharged_by(guarded), guarded);
    }
}
