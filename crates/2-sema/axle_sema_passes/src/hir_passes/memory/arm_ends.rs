//! A statement that takes the value of a choice, written once per arm.
//!
//! ```text
//!  return c ? a : b;      if (c) { return a; }   else { return b; }
//!  n = c ? a : b;         if (c) { n = a; }      else { n = b; }
//!      │
//!      └ one statement, two values          each statement takes one value
//! ```
//!
//! The rules that release objects read statements, and a statement that takes one of two
//! values has no single answer for them. The pass says what the end of an arm is; this
//! module writes the choice around it.
//!
//! Entry: a value [`HirExpr::arms_that_end_apart`] accepts. Exit: the statement that
//! stands for it. An arm that never gives a value (`0 => exit(2)`) is run, and leaves by
//! itself.

use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind};

/// What takes the value of each arm.
pub(super) trait ArmEnds: NodeBuilder {
    /// The statement that takes `value`, the one an arm gives.
    fn take(&mut self, value: HirExpr) -> HirStmtKind;

    /// The statement that takes the value of `choice` arm by arm; the value of anything
    /// else is taken whole.
    fn take_from_each_arm(&mut self, choice: HirExpr) -> HirStmtKind {
        match choice.kind {
            HirExprKind::Ternary(ternary) => HirStmtKind::If(HirIfStmt {
                condition: *ternary.cond,
                then_block: self.arm(*ternary.then_expr),
                else_arm: Some(HirElse::Block(self.arm(*ternary.else_expr))),
            }),
            HirExprKind::Match(matched) => HirStmtKind::Expression(HirExpr {
                ty: HirType::Unit,
                kind: HirExprKind::Match(self.arms(matched)),
                ..choice
            }),
            kind => self.take(HirExpr { kind, ..choice }),
        }
    }

    fn arms(&mut self, matched: HirMatch) -> HirMatch {
        let arms = matched.arms.into_iter().map(|arm| {
            let span = arm.body.span;
            let body = HirExprKind::Block(Box::new(self.arm(arm.body)));
            HirMatchArm {
                body: self.build_expr(span, HirType::Unit, body),
                pattern: arm.pattern,
                guard: arm.guard,
                span: arm.span,
            }
        });
        HirMatch {
            arms: arms.collect(),
            scrutinee: matched.scrutinee,
        }
    }

    /// The block an arm giving `value` becomes.
    fn arm(&mut self, value: HirExpr) -> HirBlock {
        let span = value.span;
        HirBlock::new(vec![self.end_of_arm(value)], span)
    }

    /// The last statement of an arm giving `value`.
    fn end_of_arm(&mut self, value: HirExpr) -> HirStmt {
        let span = value.span;
        let end = match value.leaves_join() {
            true => HirStmtKind::Expression(value),
            false => self.take(value),
        };
        HirStmt::new(end, span)
    }
}
