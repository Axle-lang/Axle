//! The guard `q > self.field`, which both call-site discharges carry to the
//! calls it dominates.
//!
//! [`positivity_discharge`](super::positivity_discharge) reads it as `q >= 1` when
//! the field is never negative, [`grow_precondition`](super::grow_precondition) as
//! `len <= q` when the field bounds the length.
//!
//! Entry: the condition of an `if`. Exit: the comparison it proves in the
//! then-arm, `None` for any other shape, which leaves the call unproven.

use axle_hir_core::ids::ParamId;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::hir_analyses::relational::domain::decompose::self_field;
use crate::hir_analyses::relational::domain::terms::Term;

/// `term > self.<field>`, established by a dominating condition.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct FieldGuard {
    /// The bare binding on the larger side.
    pub(super) term: Term,
    /// The field on the smaller side, by flattened index.
    pub(super) field: FieldIndex,
}

impl FieldGuard {
    /// What `condition` proves where it holds, in either spelling:
    /// `q > self.field` or `self.field < q`.
    pub(super) fn proven_by(condition: &HirExpr, receiver: Option<ParamId>) -> Option<Self> {
        let HirExprKind::CmpBinary(comparison) = &condition.kind else {
            return None;
        };
        let (larger, smaller) = match comparison.op {
            CmpOp::Greater => (&comparison.lhs, &comparison.rhs),
            CmpOp::Less => (&comparison.rhs, &comparison.lhs),
            CmpOp::Eq | CmpOp::NotEq | CmpOp::LessEq | CmpOp::GreaterEq => return None,
        };
        Some(FieldGuard {
            term: Term::named_by(larger)?,
            field: self_field(smaller, receiver)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{HirCmpBinary, HirFieldExpr};

    use super::*;

    const RECEIVER: ParamId = ParamId::new(0);
    const CAPACITY: ParamId = ParamId::new(1);
    const CAP_FIELD: FieldIndex = FieldIndex::new(2);

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn param(id: ParamId) -> HirExpr {
        expr(HirType::I64, HirExprKind::Param(id))
    }

    fn cap_of(receiver: HirExpr) -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(receiver),
                index: CAP_FIELD,
                origin: TypeId::new(1),
                bytes: AccessBytes::default(),
                load_attrs: Default::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    fn compare(lhs: HirExpr, op: CmpOp, rhs: HirExpr) -> HirExpr {
        expr(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                lhs: Box::new(lhs),
                op,
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        )
    }

    #[test]
    fn test_proven_by_reads_both_spellings_as_one_guard() {
        let guard = FieldGuard {
            term: Term::Param(CAPACITY),
            field: CAP_FIELD,
        };
        let greater = compare(param(CAPACITY), CmpOp::Greater, cap_of(param(RECEIVER)));
        let less = compare(cap_of(param(RECEIVER)), CmpOp::Less, param(CAPACITY));
        assert_eq!(FieldGuard::proven_by(&greater, Some(RECEIVER)), Some(guard));
        assert_eq!(FieldGuard::proven_by(&less, Some(RECEIVER)), Some(guard));
    }

    /// `q >= self.cap` admits `q == self.cap`, and the reversed strict spellings
    /// prove `q` smaller: neither puts `q` above the field.
    #[test]
    fn test_proven_by_refuses_a_comparison_that_is_not_strictly_greater() {
        for op in [
            CmpOp::Eq,
            CmpOp::NotEq,
            CmpOp::Less,
            CmpOp::LessEq,
            CmpOp::GreaterEq,
        ] {
            let condition = compare(param(CAPACITY), op, cap_of(param(RECEIVER)));
            assert_eq!(FieldGuard::proven_by(&condition, Some(RECEIVER)), None);
        }
    }

    /// The field of another object says nothing about `self`'s.
    #[test]
    fn test_proven_by_refuses_a_field_read_off_another_object() {
        let condition = compare(param(CAPACITY), CmpOp::Greater, cap_of(param(CAPACITY)));
        assert_eq!(FieldGuard::proven_by(&condition, Some(RECEIVER)), None);
        let in_a_free_function = compare(param(CAPACITY), CmpOp::Greater, cap_of(param(RECEIVER)));
        assert_eq!(FieldGuard::proven_by(&in_a_free_function, None), None);
    }
}
