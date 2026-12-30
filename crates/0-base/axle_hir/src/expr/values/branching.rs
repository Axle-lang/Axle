//! Which expressions pick one of several sub-values at run time.
//!
//! The chooser is the part a value-flow pass must treat as a fork: a count
//! raised for the value has to be raised on every path that can yield it.
//! [`HirExpr::value_leaves`] then names the values the paths end in.

use axle_hir_core::ids::LocalId;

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

    /// The operands the paths of a choice end in, each with the casts around it;
    /// `self` alone when it chooses nothing.
    ///
    /// ```text
    ///  c ? t : (d ? { f(); u } : new C())      t, { f(); u }, new C()
    /// ```
    ///
    /// A block is one operand, whatever its tail names: what it runs first stands
    /// between the choice and that tail.
    pub fn choice_operands(&self) -> Vec<&HirExpr> {
        let chooser = self.peel_casts();
        if !chooser.is_branching_value() {
            return vec![self];
        }
        chooser
            .value_children()
            .into_iter()
            .flatten()
            .flat_map(HirExpr::choice_operands)
            .collect()
    }

    /// The first of [`Self::choice_operands`] that is a read of `local`.
    pub fn choice_operand_reading_mut(&mut self, local: LocalId) -> Option<&mut HirExpr> {
        if !self.peel_casts().is_branching_value() {
            let reads = self.reads_local_under_casts() == Some(local);
            return reads.then_some(self);
        }
        if let HirExprKind::Cast(ref mut cast) = self.kind {
            return cast.expr.choice_operand_reading_mut(local);
        }
        self.value_children_mut()?
            .into_iter()
            .find_map(|operand| operand.choice_operand_reading_mut(local))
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

    /// Whether evaluating `self` hands its reader a strong count of its own: a counted
    /// object just made, a count raised on an owned value or through a `Weak<T>`, what
    /// a call or a wait hands back. A `null` qualifies: it leaves no count to raise. The
    /// node is read bare: a branch is asked path by path.
    pub fn arrives_with_a_count(&self) -> bool {
        matches!(
            self.kind,
            HirExprKind::SharedAlloc(_)
                | HirExprKind::ShareOwned(_)
                | HirExprKind::UpgradeWeak(_)
                | HirExprKind::Call(_)
                | HirExprKind::Await(_)
                | HirExprKind::AwaitTimeout(_)
                | HirExprKind::NullLiteral
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirConditional, HirNullCoalesce};
    use crate::stmt::HirBlock;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I32, kind)
    }

    #[test]
    fn test_arrives_with_a_count_accepts_a_count_just_raised() {
        let owned = || expr(HirExprKind::Local(LocalId::new(1)));
        let raised = [
            expr(HirExprKind::ShareOwned(Box::new(owned()))),
            expr(HirExprKind::UpgradeWeak(Box::new(owned()))),
            expr(HirExprKind::NullLiteral),
        ];
        for value in raised {
            assert!(value.arrives_with_a_count(), "{value:?}");
        }
    }

    #[test]
    fn test_arrives_with_a_count_refuses_a_read_and_a_weak_count() {
        let handle = || expr(HirExprKind::Local(LocalId::new(1)));
        let without = [handle(), expr(HirExprKind::Downgrade(Box::new(handle())))];
        for value in without {
            assert!(!value.arrives_with_a_count(), "{value:?}");
        }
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

    const CHOSEN: LocalId = LocalId::new(3);

    fn choice(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        }))
    }

    fn block_yielding(tail: HirExpr) -> HirExpr {
        let block = HirBlock::with_result(Vec::new(), tail, Span::new(0, 1));
        expr(HirExprKind::Block(Box::new(block)))
    }

    fn name() -> HirExpr {
        expr(HirExprKind::Local(CHOSEN))
    }

    #[test]
    fn test_choice_operands_follow_every_path_and_stop_at_a_block() {
        let nested = choice(name(), choice(block_yielding(name()), name()));
        let names: Vec<_> = nested
            .choice_operands()
            .into_iter()
            .map(HirExpr::reads_local)
            .collect();
        assert_eq!(names, [Some(CHOSEN), None, Some(CHOSEN)]);
        assert_eq!(name().choice_operands().len(), 1);
    }

    /// An operand already replaced is passed over, so each call finds the next read.
    #[test]
    fn test_choice_operand_reading_mut_finds_each_read_once_replaced() {
        let mut nested = choice(name(), choice(expr(HirExprKind::NullLiteral), name()));
        for _ in 0..2 {
            let found = nested
                .choice_operand_reading_mut(CHOSEN)
                .expect("a path still ends in the name");
            *found = block_yielding(name());
        }
        assert!(nested.choice_operand_reading_mut(CHOSEN).is_none());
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
