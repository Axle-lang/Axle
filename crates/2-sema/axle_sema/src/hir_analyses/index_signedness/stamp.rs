//! Pass 2 — stamp the precomputed `nonneg` set onto every
//! `HirIndexExpr`, `HirLValue::Index`, and `HirRangeBinary` payload.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, IndexSignedness, LocalId, RangeSignedness,
};

use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

pub(super) fn stamp_block(block: &mut HirBlock, nonneg: &HashSet<LocalId>) {
    let mut stamper = IndexStamper { nonneg };
    stamper.visit_block(block);
}

/// Stamps `idx_signedness` / `RangeSignedness` everywhere, carrying the
/// precomputed `nonneg` local set as read-only context. Descent is the
/// canonical walk, so index expressions inside lvalue receivers
/// (`a[i][j] = …`) are stamped too — a hand-rolled walk would have to
/// remember to recurse into the receiver to reach them.
struct IndexStamper<'a> {
    nonneg: &'a HashSet<LocalId>,
}

impl HirVisitMut for IndexStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                i.idx_signedness = classify_idx(&i.idx, self.nonneg);
            }
            HirExprKind::RangeBinary(r) => {
                let both_nonneg =
                    idx_is_nonneg(&r.lo, self.nonneg) && idx_is_nonneg(&r.hi, self.nonneg);
                r.signedness = if both_nonneg {
                    RangeSignedness::BothNonNeg
                } else {
                    RangeSignedness::MixedSigned
                };
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index {
            idx,
            idx_signedness,
            ..
        } = lvalue
        {
            *idx_signedness = classify_idx(idx, self.nonneg);
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}

fn classify_idx(idx: &HirExpr, nonneg: &HashSet<LocalId>) -> IndexSignedness {
    if idx_is_nonneg(idx, nonneg) {
        IndexSignedness::KnownNonNeg
    } else {
        IndexSignedness::Signed
    }
}

/// `true` when `expr` is provably ≥ 0 — a non-negative literal or a
/// local in the `nonneg` set.
///
/// The literal half asks the one reader ([`literal_proves_nonneg`]) rather
/// than comparing here; the local half is a membership test in the set the
/// collector already deposited and read back.
fn idx_is_nonneg(expr: &HirExpr, nonneg: &HashSet<LocalId>) -> bool {
    if literal_proves_nonneg(expr).is_some() {
        return true;
    }
    matches!(&expr.kind, HirExprKind::Local(id) if nonneg.contains(id))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirRangeBinary, HirType, ParamId};

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    #[test]
    fn test_classify_idx_nonneg_literal_is_known_nonneg() {
        let set = HashSet::new();
        assert_eq!(
            classify_idx(&expr(HirExprKind::IntLiteral(3)), &set),
            IndexSignedness::KnownNonNeg
        );
    }

    #[test]
    fn test_classify_idx_negative_literal_is_signed() {
        let set = HashSet::new();
        assert_eq!(
            classify_idx(&expr(HirExprKind::IntLiteral(-1)), &set),
            IndexSignedness::Signed
        );
    }

    #[test]
    fn test_classify_idx_local_in_set_is_known_nonneg() {
        let mut set = HashSet::new();
        set.insert(LocalId::new(4));
        assert_eq!(
            classify_idx(&expr(HirExprKind::Local(LocalId::new(4))), &set),
            IndexSignedness::KnownNonNeg
        );
    }

    #[test]
    fn test_classify_idx_local_not_in_set_is_signed() {
        let set = HashSet::new();
        assert_eq!(
            classify_idx(&expr(HirExprKind::Local(LocalId::new(4))), &set),
            IndexSignedness::Signed
        );
    }

    #[test]
    fn test_classify_idx_param_is_signed() {
        // A bare parameter read is never proven nonneg → conservative.
        let set = HashSet::new();
        assert_eq!(
            classify_idx(&expr(HirExprKind::Param(ParamId::new(0))), &set),
            IndexSignedness::Signed
        );
    }

    #[test]
    fn test_stamp_range_both_literal_nonneg_is_both_nonneg() {
        let mut e = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(expr(HirExprKind::IntLiteral(0))),
            hi: Box::new(expr(HirExprKind::IntLiteral(8))),
            signedness: RangeSignedness::MixedSigned,
        }));
        let nonneg = HashSet::new();
        let mut stamper = IndexStamper { nonneg: &nonneg };
        stamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::RangeBinary(r) => {
                assert_eq!(r.signedness, RangeSignedness::BothNonNeg)
            }
            _ => panic!("expected RangeBinary"),
        }
    }

    #[test]
    fn test_stamp_range_negative_lo_is_mixed_signed() {
        let mut e = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(expr(HirExprKind::IntLiteral(-1))),
            hi: Box::new(expr(HirExprKind::IntLiteral(8))),
            signedness: RangeSignedness::BothNonNeg,
        }));
        let nonneg = HashSet::new();
        let mut stamper = IndexStamper { nonneg: &nonneg };
        stamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::RangeBinary(r) => {
                assert_eq!(r.signedness, RangeSignedness::MixedSigned)
            }
            _ => panic!("expected RangeBinary"),
        }
    }
}
