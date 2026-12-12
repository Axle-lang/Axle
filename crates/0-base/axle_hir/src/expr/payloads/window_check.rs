//! A cast whose target is a bounded integer: the store of a value into a window
//! the lowering could not show it fits.
//!
//! A [`HirCastExpr`] with kind [`CastKind::CheckedIntNarrowing`] and a target
//! that declares a window — sema builds one at each store into a bounded slot it
//! cannot prove. This file is the one door that reads that shape and the one that
//! withdraws it when the operand is proven inside the window. The proof either
//! withdraws every such cast or the program is refused (`E0820`), so none reaches
//! codegen.

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::BoundedWindow;

use super::HirCastExpr;

impl HirCastExpr {
    /// The window this cast holds its operand to, when it is a store check.
    pub fn window_check(&self) -> Option<BoundedWindow> {
        if self.kind == CastKind::CheckedIntNarrowing {
            self.to.declared_window()
        } else {
            None
        }
    }

    /// Withdraw the check: the operand was proven inside the window, so the
    /// conversion is the plain one and codegen emits no compare.
    ///
    /// Written by the window proof (`hir_analyses::range::window`) alone, and
    /// only from a proof of the operand's interval — the same analysis that reads
    /// the window back as a premise, so a check is dropped only on the evidence
    /// the premise stands on.
    pub fn discharge_window_check(&mut self) {
        if self.window_check().is_some() {
            self.kind = CastKind::IntTruncation;
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use super::*;
    use crate::expr::{HirExpr, HirExprKind};

    fn store_check() -> HirCastExpr {
        HirCastExpr {
            expr: Box::new(HirExpr::new(
                HirNodeId::new(1),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(5),
            )),
            to: HirType::bounded(HirType::I32, BoundedWindow { lo: 0, hi: 27 }),
            kind: CastKind::CheckedIntNarrowing,
            narrowing_fit: Default::default(),
            signedness: ScalarSignedness::Signed,
        }
    }

    #[test]
    fn test_window_check_is_a_checked_narrowing_into_a_bounded_type() {
        assert_eq!(
            store_check().window_check(),
            Some(BoundedWindow { lo: 0, hi: 27 })
        );
    }

    #[test]
    fn test_window_check_of_a_plain_narrowing_is_none() {
        let mut plain = store_check();
        plain.to = HirType::I8;
        assert_eq!(plain.window_check(), None);
    }

    #[test]
    fn test_discharge_window_check_makes_the_conversion_plain() {
        let mut cast = store_check();
        cast.discharge_window_check();
        assert_eq!(cast.kind, CastKind::IntTruncation);
        assert_eq!(cast.window_check(), None);
    }
}
