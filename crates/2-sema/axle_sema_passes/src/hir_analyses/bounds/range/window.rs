//! The store check of a bounded slot, discharged by the interval that proves it.
//!
//! A cast into a bounded type (`coerce::window_store`) stands for a store the
//! lowering could not show to fit. When the interpreter proves the operand inside
//! the window the cast is withdrawn and the store is the plain conversion; one it
//! cannot prove is left for the contract check (`hir_checks::window_contract`) to
//! refuse, so no check of a window ever reaches codegen.
//!
//! Entry: the converged round of the window proof ([`super::RangeMode::Window`])
//! and its interval for the operand. Exit: the cast either still a check or plain,
//! never in between — the verdict is the kernel's [`value_verdict`], which reads ⊥
//! as proving nothing. This file is the one writer of
//! [`HirCastExpr::discharge_window_check`].

use axle_interval::arith_fit::{value_verdict, FitVerdict, ValueObligation};
use axle_interval::Interval;

use axle_hir::expr::HirCastExpr;

/// Withdraw the store check of `cast` when `operand` is proven inside its
/// window; a cast that is not a store check is left alone.
///
/// One-way by design: a check dropped on a sound interval stays dropped. The
/// window round visits each node once, at its converged state.
pub(super) fn discharge_proven_window(cast: &mut HirCastExpr, operand: Interval) {
    let Some(window) = cast.window_check().and_then(|declared| declared.window()) else {
        return;
    };
    let verdict = value_verdict(&ValueObligation {
        value: operand,
        window,
    });
    if verdict == FitVerdict::Proven {
        cast.discharge_window_check();
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::{BoundedWindow, HirType, ScalarSignedness};

    use axle_hir::expr::{HirExpr, HirExprKind};

    use super::*;

    fn store_check() -> HirCastExpr {
        HirCastExpr {
            expr: Box::new(HirExpr::new(
                HirNodeId::new(1),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            to: HirType::bounded(HirType::I32, BoundedWindow { lo: 0, hi: 27 }),
            kind: CastKind::CheckedIntNarrowing,
            narrowing_fit: Default::default(),
            signedness: ScalarSignedness::Signed,
        }
    }

    #[test]
    fn test_discharge_proven_window_operand_inside_drops_the_check() {
        let mut cast = store_check();
        discharge_proven_window(&mut cast, Interval::range(3, 9));
        assert_eq!(cast.kind, CastKind::IntTruncation);
    }

    #[test]
    fn test_discharge_proven_window_operand_reaching_outside_keeps_the_check() {
        let mut cast = store_check();
        discharge_proven_window(&mut cast, Interval::range(3, 28));
        assert_eq!(cast.kind, CastKind::CheckedIntNarrowing);
        discharge_proven_window(&mut cast, Interval::top());
        assert_eq!(cast.kind, CastKind::CheckedIntNarrowing);
    }

    #[test]
    fn test_discharge_proven_window_empty_operand_proves_nothing() {
        let mut cast = store_check();
        discharge_proven_window(&mut cast, Interval::empty());
        assert_eq!(cast.kind, CastKind::CheckedIntNarrowing);
    }
}
