//! What a condition proves about the names it tests against `null`.
//!
//! ```text
//!  condition            when it holds        when it fails
//!  p != null            p is not null        p is null
//!  p == null            p is null            p is not null
//!  !c                   what c failing says  what c holding says
//!  a && b               both sides           nothing
//!  a || b               nothing              both sides
//! ```
//!
//! "Nothing" is a choice between two facts, which no list of facts can say. A
//! field is never named here: a second read of it may find another value.

use axle_hir_core::ops::{CmpOp, LogicOp, UnaryOp};

use crate::expr::{Binding, HirExpr, HirExprKind};

/// Which way a condition went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionOutcome {
    Holds,
    Fails,
}

impl ConditionOutcome {
    fn opposite(self) -> Self {
        match self {
            ConditionOutcome::Holds => ConditionOutcome::Fails,
            ConditionOutcome::Fails => ConditionOutcome::Holds,
        }
    }
}

/// What a test against `null` settles about the name it tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nullness {
    Null,
    NotNull,
}

impl HirExpr {
    /// The names this condition settles against `null` once it went `outcome`.
    pub fn null_tests_when(&self, outcome: ConditionOutcome) -> Vec<(Binding, Nullness)> {
        if let HirExprKind::Unary(unary) = &self.kind {
            return match unary.op {
                UnaryOp::LogicalNot => unary.operand.null_tests_when(outcome.opposite()),
                UnaryOp::Neg | UnaryOp::BitNot => Vec::new(),
            };
        }
        if let HirExprKind::LogicBinary(logic) = &self.kind {
            return match (logic.op, outcome) {
                (LogicOp::And, ConditionOutcome::Holds)
                | (LogicOp::Or, ConditionOutcome::Fails) => {
                    let mut settled = logic.lhs.null_tests_when(outcome);
                    settled.extend(logic.rhs.null_tests_when(outcome));
                    settled
                }
                (LogicOp::And, ConditionOutcome::Fails)
                | (LogicOp::Or, ConditionOutcome::Holds) => Vec::new(),
            };
        }
        self.null_test_when(outcome).into_iter().collect()
    }

    /// [`Self::null_tests_when`] for one comparison, `null` written on either side.
    fn null_test_when(&self, outcome: ConditionOutcome) -> Option<(Binding, Nullness)> {
        let HirExprKind::CmpBinary(comparison) = &self.kind else {
            return None;
        };
        let tested = match (
            comparison.lhs.is_null_literal(),
            comparison.rhs.is_null_literal(),
        ) {
            (false, true) => &comparison.lhs,
            (true, false) => &comparison.rhs,
            (true, true) | (false, false) => return None,
        };
        let established = match outcome {
            ConditionOutcome::Holds => comparison.op,
            ConditionOutcome::Fails => comparison.op.negated(),
        };
        let nullness = match established {
            CmpOp::Eq => Nullness::Null,
            CmpOp::NotEq => Nullness::NotNull,
            CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => return None,
        };
        Some((tested.kind.named_binding()?, nullness))
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use super::ConditionOutcome::{Fails, Holds};
    use super::Nullness::{NotNull, Null};
    use super::*;
    use crate::expr::{HirCmpBinary, HirLogicBinary, HirUnaryExpr};

    const P: LocalId = LocalId::new(1);
    const Q: LocalId = LocalId::new(2);

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::Bool, kind)
    }

    fn compared(op: CmpOp, lhs: HirExprKind, rhs: HirExprKind) -> HirExpr {
        node(HirExprKind::CmpBinary(HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(node(lhs)),
            rhs: Box::new(node(rhs)),
            unified_ty: HirType::I32,
        }))
    }

    fn is_null(name: LocalId) -> HirExpr {
        compared(
            CmpOp::Eq,
            HirExprKind::Local(name),
            HirExprKind::NullLiteral,
        )
    }

    fn is_not_null(name: LocalId) -> HirExpr {
        compared(
            CmpOp::NotEq,
            HirExprKind::NullLiteral,
            HirExprKind::Local(name),
        )
    }

    fn not(condition: HirExpr) -> HirExpr {
        node(HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::LogicalNot,
            operand: Box::new(condition),
            exactness: Default::default(),
        }))
    }

    fn joined(op: LogicOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::LogicBinary(HirLogicBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }))
    }

    #[test]
    fn test_null_tests_when_a_comparison_settles_its_name_both_ways() {
        let p = Binding::Local(P);
        assert_eq!(is_null(P).null_tests_when(Holds), [(p, Null)]);
        assert_eq!(is_null(P).null_tests_when(Fails), [(p, NotNull)]);
        assert_eq!(is_not_null(P).null_tests_when(Holds), [(p, NotNull)]);
        assert_eq!(is_not_null(P).null_tests_when(Fails), [(p, Null)]);
    }

    #[test]
    fn test_null_tests_when_a_negation_swaps_the_outcome_each_time() {
        let p = Binding::Local(P);
        assert_eq!(not(is_null(P)).null_tests_when(Holds), [(p, NotNull)]);
        assert_eq!(not(not(is_null(P))).null_tests_when(Holds), [(p, Null)]);
    }

    /// One side of a failed `&&` is false, and which one is not known.
    #[test]
    fn test_null_tests_when_two_tests_settle_both_names_or_none() {
        let both = [(Binding::Local(P), Null), (Binding::Local(Q), Null)];
        let and = joined(LogicOp::And, is_null(P), is_null(Q));
        assert_eq!(and.null_tests_when(Holds), both);
        assert!(and.null_tests_when(Fails).is_empty());

        let or = joined(LogicOp::Or, is_not_null(P), is_not_null(Q));
        assert_eq!(or.null_tests_when(Fails), both);
        assert!(or.null_tests_when(Holds).is_empty());
    }

    #[test]
    fn test_null_tests_when_nothing_is_tested_against_null_settles_nothing() {
        let names = compared(CmpOp::Eq, HirExprKind::Local(P), HirExprKind::Local(Q));
        let nulls = compared(
            CmpOp::Eq,
            HirExprKind::NullLiteral,
            HirExprKind::NullLiteral,
        );
        let ordered = compared(CmpOp::Less, HirExprKind::Local(P), HirExprKind::NullLiteral);
        for condition in [names, nulls, ordered] {
            assert!(condition.null_tests_when(Holds).is_empty());
            assert!(condition.null_tests_when(Fails).is_empty());
        }
    }
}
