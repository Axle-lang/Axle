//! Pass 2 — stamp the precomputed `nonneg` set onto every
//! `HirIndexExpr`, `HirLValue::Index`, and `HirRangeBinary` payload.

use super::literal_nonneg;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, IndexSignedness, LocalId, RangeSignedness,
};
use std::collections::HashSet;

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
                r.signedness = if literal_nonneg(&r.lo) && literal_nonneg(&r.hi) {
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
fn idx_is_nonneg(expr: &HirExpr, nonneg: &HashSet<LocalId>) -> bool {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => *n >= 0,
        HirExprKind::Local(id) => nonneg.contains(id),
        _ => false,
    }
}
