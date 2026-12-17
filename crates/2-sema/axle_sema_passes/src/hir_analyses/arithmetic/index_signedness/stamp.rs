//! Pass 2 — stamp the precomputed `nonneg` set onto every
//! `HirIndexExpr`, `HirLValue::Index`, and `HirRangeBinary` payload.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::{IndexSignedness, RangeSignedness};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use super::window_seed::WindowNonneg;
use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// Stamp every index site of `block`, reading the non-negativity facts the
/// collectors deposited.
pub(super) fn stamp_block(block: &mut HirBlock, nonneg: &HashSet<LocalId>, windows: &WindowNonneg) {
    let mut stamper = IndexStamper { nonneg, windows };
    stamper.visit_block(block);
}

/// Stamps `idx_signedness` / `RangeSignedness` everywhere, carrying the
/// precomputed `nonneg` local set and the window-proven slots as read-only
/// context. Descent is the canonical walk, so index expressions inside lvalue
/// receivers (`a[i][j] = …`) are stamped too — a hand-rolled walk would have to
/// remember to recurse into the receiver to reach them.
struct IndexStamper<'a> {
    nonneg: &'a HashSet<LocalId>,
    windows: &'a WindowNonneg,
}

impl HirVisitMut for IndexStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                i.set_idx_signedness(self.classify_idx(&i.idx));
            }
            HirExprKind::RangeBinary(r) => {
                let both_nonneg = self.is_nonneg(&r.lo) && self.is_nonneg(&r.hi);
                let signedness = match both_nonneg {
                    true => RangeSignedness::BothNonNeg,
                    false => RangeSignedness::MixedSigned,
                };
                r.set_signedness(signedness);
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index { idx, .. } = lvalue {
            let signedness = self.classify_idx(idx);
            lvalue.set_index_idx_signedness(signedness);
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}

impl IndexStamper<'_> {
    fn classify_idx(&self, idx: &HirExpr) -> IndexSignedness {
        if self.is_nonneg(idx) {
            IndexSignedness::KnownNonNeg
        } else {
            IndexSignedness::Signed
        }
    }

    /// `true` when `expr` is ≥ 0 by its type or by proof.
    ///
    /// A value of an unsigned type is non-negative by its type, and reading it
    /// signed is wrong rather than merely slower: `250u8` sign-extended is `-6`,
    /// which traps an index that is in bounds, and a `u32` range bound past
    /// `i32::MAX` compared signed reads negative, so the loop runs no iteration.
    fn is_nonneg(&self, expr: &HirExpr) -> bool {
        expr.ty.int_kind().is_some_and(|k| !k.is_signed()) || self.proven_nonneg(expr)
    }

    /// `true` when `expr` is provably ≥ 0 — a non-negative literal, a local in
    /// the `nonneg` set, or a read of a slot its window proves.
    ///
    /// The literal half asks the one reader ([`literal_proves_nonneg`]) rather
    /// than comparing here; the slot halves are membership tests in sets the
    /// collectors already deposited and read back.
    fn proven_nonneg(&self, expr: &HirExpr) -> bool {
        if literal_proves_nonneg(expr).is_some() {
            return true;
        }
        if let HirExprKind::Local(id) = &expr.kind {
            return self.nonneg.contains(id) || self.windows.locals.contains(id);
        }
        if let HirExprKind::Param(id) = &expr.kind {
            return self.windows.params.contains(id);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirRangeBinary;

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    /// The stamper over `nonneg` and no window-proven slot.
    fn classify(idx: &HirExpr, nonneg: &HashSet<LocalId>) -> IndexSignedness {
        let windows = WindowNonneg::default();
        IndexStamper {
            nonneg,
            windows: &windows,
        }
        .classify_idx(idx)
    }

    #[test]
    fn test_classify_idx_nonneg_literal_is_known_nonneg() {
        let set = HashSet::new();
        assert_eq!(
            classify(&expr(HirExprKind::IntLiteral(3)), &set),
            IndexSignedness::KnownNonNeg
        );
    }

    #[test]
    fn test_classify_idx_negative_literal_is_signed() {
        let set = HashSet::new();
        assert_eq!(
            classify(&expr(HirExprKind::IntLiteral(-1)), &set),
            IndexSignedness::Signed
        );
    }

    #[test]
    fn test_classify_idx_local_in_set_is_known_nonneg() {
        let mut set = HashSet::new();
        set.insert(LocalId::new(4));
        assert_eq!(
            classify(&expr(HirExprKind::Local(LocalId::new(4))), &set),
            IndexSignedness::KnownNonNeg
        );
    }

    #[test]
    fn test_classify_idx_local_not_in_set_is_signed() {
        let set = HashSet::new();
        assert_eq!(
            classify(&expr(HirExprKind::Local(LocalId::new(4))), &set),
            IndexSignedness::Signed
        );
    }

    #[test]
    fn test_classify_idx_param_is_signed() {
        // A bare parameter read is never proven nonneg → conservative.
        let set = HashSet::new();
        assert_eq!(
            classify(&expr(HirExprKind::Param(ParamId::new(0))), &set),
            IndexSignedness::Signed
        );
    }

    /// A parameter whose window proves it non-negative is known non-negative, and
    /// its neighbour without one stays signed.
    #[test]
    fn test_classify_idx_window_proven_param_is_known_nonneg() {
        let nonneg = HashSet::new();
        let windows = WindowNonneg {
            params: HashSet::from([ParamId::new(1)]),
            ..Default::default()
        };
        let stamper = IndexStamper {
            nonneg: &nonneg,
            windows: &windows,
        };
        assert_eq!(
            stamper.classify_idx(&expr(HirExprKind::Param(ParamId::new(1)))),
            IndexSignedness::KnownNonNeg
        );
        assert_eq!(
            stamper.classify_idx(&expr(HirExprKind::Param(ParamId::new(0)))),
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
        let windows = WindowNonneg::default();
        let mut stamper = IndexStamper {
            nonneg: &nonneg,
            windows: &windows,
        };
        stamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::RangeBinary(r) => {
                assert_eq!(r.signedness, RangeSignedness::BothNonNeg)
            }
            _ => panic!("expected RangeBinary"),
        }
    }

    /// A `u32` bound past `i32::MAX` is still a count: compared signed it reads
    /// negative and the loop runs no iteration.
    #[test]
    fn test_stamp_range_unsigned_bounds_are_both_nonneg() {
        let unsigned = |kind| HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::U32, kind);
        let mut e = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(unsigned(HirExprKind::Local(LocalId::new(1)))),
            hi: Box::new(unsigned(HirExprKind::Local(LocalId::new(2)))),
            signedness: RangeSignedness::MixedSigned,
        }));
        let nonneg = HashSet::new();
        let windows = WindowNonneg::default();
        let mut stamper = IndexStamper {
            nonneg: &nonneg,
            windows: &windows,
        };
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
        let windows = WindowNonneg::default();
        let mut stamper = IndexStamper {
            nonneg: &nonneg,
            windows: &windows,
        };
        stamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::RangeBinary(r) => {
                assert_eq!(r.signedness, RangeSignedness::MixedSigned)
            }
            _ => panic!("expected RangeBinary"),
        }
    }

    /// A `u8` index widens by zero-extension whatever its value, where an
    /// `i8` one of unknown sign keeps the sign-extension.
    #[test]
    fn test_classify_idx_unsigned_type_is_known_nonneg() {
        let param = |ty| {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                ty,
                HirExprKind::Param(ParamId::new(0)),
            )
        };
        let nothing = HashSet::new();
        assert_eq!(
            classify(&param(HirType::U8), &nothing),
            IndexSignedness::KnownNonNeg
        );
        assert_eq!(
            classify(&param(HirType::I8), &nothing),
            IndexSignedness::Signed
        );
    }
}
