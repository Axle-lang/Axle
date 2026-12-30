//! The bounded slots whose declared window proves an index non-negative.
//!
//! A slot typed `i32<0..28>` holds `0` through `27` at every read, because every
//! store into it went through the window check. That promise is a premise the
//! pass can take without reading any value flow, so a read of such a slot is
//! non-negative for the same reason a literal is: it is stated in the program.
//!
//! This is a **depositor**, like the literal seed: the claim is the window, the
//! verdict is the one reader's ([`crate::hir_analyses::nonneg_facts`]). Which
//! slots state a premise at all — never written, never address-taken, a window
//! that is not inverted — is [`BoundedSlots`]'s answer alone, so this pass and
//! every other reader of declared windows agree on it.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_interval::Interval;

use axle_hir::program::HirFunction;

use axle_sema_facts::int::bounded_slots::BoundedSlots;

use crate::hir_analyses::nonneg_facts::{term_key, NonNegFacts, SRC_DECLARED_WINDOW};

/// The locals and parameters of one function whose window floor is `>= 0` and
/// that the body never writes.
#[derive(Debug, Default)]
pub(super) struct WindowNonneg {
    pub(super) locals: HashSet<LocalId>,
    pub(super) params: HashSet<ParamId>,
}

impl WindowNonneg {
    /// The bounded slots of `function` that prove non-negative.
    pub(super) fn of(function: &HirFunction) -> Self {
        let slots = BoundedSlots::of(function);
        let locals = function
            .locals
            .iter()
            .filter(|local| {
                slots
                    .local(local.id)
                    .is_some_and(|window| window_proves_nonneg(window, u32::from(local.id)))
            })
            .map(|local| local.id)
            .collect();
        let params = function
            .params
            .iter()
            .filter(|param| {
                slots
                    .param(param.id)
                    .is_some_and(|window| window_proves_nonneg(window, u32::from(param.id)))
            })
            .map(|param| param.id)
            .collect();
        Self { locals, params }
    }
}

/// Deposit `window` for the slot numbered `slot` and read the verdict back. A
/// number the key space has no room for deposits nothing, which reads as
/// unproven.
fn window_proves_nonneg(window: Interval, slot: u32) -> bool {
    let Some(key) = term_key(slot) else {
        return false;
    };
    let mut facts = NonNegFacts::new();
    facts.deposit(key, window, SRC_DECLARED_WINDOW);
    facts.proves_nonneg(key)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{BoundedWindow, HirType};
    use axle_hir_core::verdict::IndexSignedness;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::HirParameter;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;
    use crate::tests::analyze_code_without_transforms;
    use crate::Transform;

    fn bounded(lo: i128, hi: i128) -> HirType {
        HirType::bounded(HirType::I32, BoundedWindow { lo, hi })
    }

    fn function_with_param(ty: HirType, body: HirBlock) -> HirFunction {
        HirFunction {
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "k".into(),
                ty,
                ..Default::default()
            }],
            body,
            ..Default::default()
        }
    }

    fn empty_body() -> HirBlock {
        HirBlock::new(Vec::new(), Span::dummy())
    }

    #[test]
    fn test_of_window_floor_at_zero_proves_a_parameter() {
        let f = function_with_param(bounded(0, 27), empty_body());
        assert!(WindowNonneg::of(&f).params.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_of_window_reaching_below_zero_proves_nothing() {
        let f = function_with_param(bounded(-2, 27), empty_body());
        assert!(WindowNonneg::of(&f).params.is_empty());
    }

    #[test]
    fn test_of_plain_integer_proves_nothing() {
        let f = function_with_param(HirType::I32, empty_body());
        assert!(WindowNonneg::of(&f).params.is_empty());
    }

    #[test]
    fn test_of_parameter_the_body_writes_is_left_out() {
        let write = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::FIRST,
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Param(ParamId::new(0)),
                    value: Box::new(HirExpr::new(
                        HirNodeId::FIRST,
                        Span::dummy(),
                        HirType::I32,
                        HirExprKind::IntLiteral(1),
                    )),
                }),
            )),
            Span::dummy(),
        );
        let f = function_with_param(bounded(0, 27), HirBlock::new(vec![write], Span::dummy()));
        assert!(WindowNonneg::of(&f).params.is_empty());
    }

    /// Every index of the one function `f`, in source order.
    struct Indexes(Vec<IndexSignedness>);

    impl HirVisit for Indexes {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Index(i) = &expr.kind {
                self.0.push(i.idx_signedness);
            }
            walk_hir_expr(self, expr);
        }
    }

    fn index_signedness_of(source: &str) -> Vec<IndexSignedness> {
        let program = analyze_code_without_transforms(
            source,
            &[Transform::AutoVectorize, Transform::InlineTrivial],
        )
        .expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "f")
            .expect("the fixture declares `f`");
        let mut indexes = Indexes(Vec::new());
        indexes.visit_block(&f.body);
        indexes.0
    }

    #[test]
    fn test_stamp_bounded_parameter_index_is_known_nonneg() {
        let kinds =
            index_signedness_of("fn f(k : i32<0..4>) : i32 { let a = [1, 2, 3, 4]; return a[k]; }");
        assert_eq!(kinds, vec![IndexSignedness::KnownNonNeg]);
    }

    #[test]
    fn test_stamp_parameter_index_with_a_window_below_zero_stays_signed() {
        let kinds = index_signedness_of(
            "fn f(k : i32<-2..4>) : i32 { let a = [1, 2, 3, 4]; return a[k]; }",
        );
        assert_eq!(kinds, vec![IndexSignedness::Signed]);
    }

    #[test]
    fn test_stamp_unbounded_parameter_index_stays_signed() {
        let kinds =
            index_signedness_of("fn f(k : i32) : i32 { let a = [1, 2, 3, 4]; return a[k]; }");
        assert_eq!(kinds, vec![IndexSignedness::Signed]);
    }
}
