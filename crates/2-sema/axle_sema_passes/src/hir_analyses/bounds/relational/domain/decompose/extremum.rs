//! The signed `min` / `max` call the difference domain can bound: `a.min(b)`
//! is below both operands, `a.max(b)` above both.
//!
//! The shape is read off the identity sema stamped on the call
//! ([`axle_hir::expr::CallEffect::int_extremum`]), never off the callee's name. An
//! operand that could write a binding is refused: the facts recorded about the
//! result name the operands' terms at the moment the statement ends, so an
//! operand evaluated before a sibling's write would be described by the wrong
//! value.

use axle_hir_core::verdict::IntExtremum;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::relational::Extremum;

/// A `min` / `max` call whose two operands are free of writes.
pub(crate) struct ExtremumCall<'a> {
    /// The first argument — the receiver of `a.min(b)`.
    pub(crate) lhs: &'a HirExpr,
    /// The second argument.
    pub(crate) rhs: &'a HirExpr,
    /// Whether the call picks the smaller or the larger operand.
    pub(crate) kind: Extremum,
}

impl<'a> ExtremumCall<'a> {
    /// The extremum `e` computes, or `None` for any other expression — a call
    /// that is not a stamped signed `min` / `max`, or one with an operand that
    /// is neither a read-only arithmetic tree nor itself such a call.
    pub(crate) fn of(e: &'a HirExpr) -> Option<Self> {
        let HirExprKind::Call(call) = &e.kind else {
            return None;
        };
        let kind = match call.effect.int_extremum()? {
            IntExtremum::Min => Extremum::Min,
            IntExtremum::Max => Extremum::Max,
        };
        let [lhs, rhs] = call.args.as_slice() else {
            return None;
        };
        (reads_only(lhs) && reads_only(rhs)).then_some(Self { lhs, rhs, kind })
    }

    /// Both operands, in argument order.
    pub(crate) fn operands(&self) -> [&'a HirExpr; 2] {
        [self.lhs, self.rhs]
    }
}

/// Whether evaluating `operand` can write nothing: a read-only arithmetic tree,
/// or a `min` / `max` call over operands that are.
fn reads_only(operand: &HirExpr) -> bool {
    operand.is_pure_arith_leaf() || ExtremumCall::of(operand).is_some()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget};

    use super::*;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::FIRST, Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn call(extremum: Option<IntExtremum>, args: Vec<HirExpr>) -> HirExpr {
        let mut effect = CallEffect::default();
        effect.set_int_extremum(extremum);
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args,
            callee_span: Span::dummy(),
            effect,
        }))
    }

    #[test]
    fn test_of_reads_the_stamped_kind_off_the_call() {
        let min = call(Some(IntExtremum::Min), vec![local(0), local(1)]);
        let max = call(Some(IntExtremum::Max), vec![local(0), local(1)]);
        assert!(matches!(
            ExtremumCall::of(&min).map(|c| c.kind),
            Some(Extremum::Min)
        ));
        assert!(matches!(
            ExtremumCall::of(&max).map(|c| c.kind),
            Some(Extremum::Max)
        ));
    }

    #[test]
    fn test_of_refuses_a_call_without_the_stamp_or_with_the_wrong_arity() {
        assert!(ExtremumCall::of(&call(None, vec![local(0), local(1)])).is_none());
        assert!(ExtremumCall::of(&call(Some(IntExtremum::Min), vec![local(0)])).is_none());
    }

    #[test]
    fn test_of_refuses_an_operand_that_may_write() {
        let nested_unstamped = call(None, vec![local(2), local(3)]);
        let min = call(Some(IntExtremum::Min), vec![local(0), nested_unstamped]);
        assert!(ExtremumCall::of(&min).is_none());
    }

    #[test]
    fn test_of_accepts_a_clamp_nested_in_an_operand() {
        let inner = call(Some(IntExtremum::Min), vec![local(0), local(1)]);
        let outer = call(Some(IntExtremum::Max), vec![inner, local(2)]);
        assert!(ExtremumCall::of(&outer).is_some());
    }
}
