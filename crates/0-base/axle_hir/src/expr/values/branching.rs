//! Which expressions pick one of several sub-values at run time.
//!
//! The chooser is the part a value-flow pass must treat as a fork: a count
//! raised for the value has to be raised on every path that can yield it.
//! [`HirExpr::value_leaves`] then names the values the paths end in.

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::HirStmtKind;

impl HirExpr {
    /// Whether `self` yields exactly one of several sub-values, chosen when it
    /// runs: a `?:`, a `match`, a `match type`, a `??`.
    ///
    /// A block yields its one tail and an array literal builds a value out of
    /// all its elements, so neither forks even though
    /// [`HirExpr::value_children`] lists their sub-values.
    pub fn is_branching_value(&self) -> bool {
        matches!(
            self.kind,
            HirExprKind::Ternary(_)
                | HirExprKind::Match(_)
                | HirExprKind::MatchType(_)
                | HirExprKind::NullCoalesce(_)
        )
    }

    /// Whether `self` is a block whose last statement raises a reference
    /// count: the shape a count-balancing pass gives an alias it must own, so
    /// the block hands its tail over with a count of its own.
    pub fn raises_its_own_count(&self) -> bool {
        let HirExprKind::Block(block) = &self.kind else {
            return false;
        };
        block.stmts.last().is_some_and(|last| {
            matches!(&last.kind, HirStmtKind::Expression(e)
                if matches!(e.kind, HirExprKind::RefcountInc { .. }))
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirNullCoalesce;
    use crate::stmt::HirBlock;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I32, kind)
    }

    #[test]
    fn test_is_branching_value_accepts_a_null_coalesce() {
        let coalesce = expr(HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: Box::new(expr(HirExprKind::NullLiteral)),
            rhs: Box::new(expr(HirExprKind::IntLiteral(1))),
            branchless: false,
        }));
        assert!(coalesce.is_branching_value());
    }

    #[test]
    fn test_is_branching_value_refuses_a_block_and_an_array_literal() {
        let block = expr(HirExprKind::Block(Box::new(HirBlock::new(
            Vec::new(),
            Span::new(0, 1),
        ))));
        let array = expr(HirExprKind::ArrayInit(vec![expr(HirExprKind::IntLiteral(
            1,
        ))]));
        assert!(!block.is_branching_value());
        assert!(!array.is_branching_value());
    }
}
