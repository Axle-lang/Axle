//! The store checks of bounded slots a function body still carries.
//!
//! Sema wraps every value stored into a bounded slot that is not provably inside
//! its window in a checked narrowing into the bounded type (a *window check*,
//! see [`HirCastExpr::window_check`]). The range proof withdraws the ones it
//! shows hold; what is left is the list this module answers, and the contract
//! check refuses each of them. Read-only, over one body.

use axle_diagnostics::Span;
use axle_hir_core::ty::{BoundedWindow, HirType};

use crate::expr::{HirExpr, HirExprKind};
use crate::program::HirFunction;
use crate::visitor::{walk_hir_expr, HirVisit};

/// One store into a bounded slot whose value is not shown to fit the window.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowCheckSite {
    /// Where the stored value is written.
    pub span: Span,
    /// The window the slot declares.
    pub window: BoundedWindow,
    /// The slot's bounded type, for rendering.
    pub slot: HirType,
}

impl HirFunction {
    /// Every window check left in this body, in walk order.
    pub fn window_checks(&self) -> Vec<WindowCheckSite> {
        let mut collector = WindowChecks { found: Vec::new() };
        collector.visit_block(&self.body);
        collector.found
    }

    /// Whether this body holds at least one window check.
    pub fn holds_window_checks(&self) -> bool {
        !self.window_checks().is_empty()
    }
}

/// The walk behind [`HirFunction::window_checks`].
struct WindowChecks {
    found: Vec<WindowCheckSite>,
}

impl HirVisit for WindowChecks {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Cast(cast) = &expr.kind {
            if let Some(window) = cast.window_check() {
                self.found.push(WindowCheckSite {
                    span: expr.span,
                    window,
                    slot: cast.to.clone(),
                });
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::ScalarSignedness;

    use super::*;
    use crate::expr::HirCastExpr;
    use crate::stmt::HirBlock;

    fn cast_into(to: HirType, kind: CastKind) -> HirExpr {
        let operand = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(operand),
                to,
                kind,
                narrowing_fit: Default::default(),
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn body_of(tail: HirExpr) -> HirFunction {
        HirFunction {
            body: HirBlock::with_result(Vec::new(), tail, Span::dummy()),
            ..Default::default()
        }
    }

    #[test]
    fn test_window_checks_lists_a_checked_narrowing_into_a_bounded_type() {
        let window = BoundedWindow { lo: 0, hi: 27 };
        let slot = HirType::bounded(HirType::I32, window);
        let f = body_of(cast_into(slot.clone(), CastKind::CheckedIntNarrowing));
        let sites = f.window_checks();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].window, window);
        assert_eq!(sites[0].slot, slot);
        assert!(f.holds_window_checks());
    }

    #[test]
    fn test_window_checks_ignores_a_plain_checked_narrowing_and_a_discharged_one() {
        let slot = HirType::bounded(HirType::I32, BoundedWindow { lo: 0, hi: 27 });
        let explicit = body_of(cast_into(HirType::I8, CastKind::CheckedIntNarrowing));
        let discharged = body_of(cast_into(slot, CastKind::IntTruncation));
        assert!(!explicit.holds_window_checks());
        assert!(!discharged.holds_window_checks());
    }
}
