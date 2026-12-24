//! Assembly of the machine's entry chain: the segmented arms become
//! `while (true) { if (__state == 0) {arm 0} else if (__state == 1) … }`.
//!
//! Entry: the arms [`Segmenter`] filled, index-paired with the predecessor
//! graph it wired. Exit: one `if` chain routing on `frame.__state`, or — for a
//! stream whose arms all came out empty, which no well-formed machine produces
//! — the same neutral `return;` the innermost arm ends on.
//!
//! The chain's shape is what makes the arms loops: an arm that sets `__state`
//! and falls out of the chain is re-dispatched by the `while (true)` header,
//! which is why the innermost arm terminates rather than falling through.

use std::mem;
use std::ops::Range;

use axle_diagnostics::Span;
use axle_hir_core::naming::MACHINE_STATE_FIELD_INDEX;
use axle_hir_core::ops::{CmpOp, LogicOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind, HirLogicBinary};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirTryCatchStmt};

use crate::hir_passes::concurrency::machine_lowering::waits::extract::return_none;

use super::protected::ProtectedArms;
use super::Segmenter;

/// One link of the chain: when it runs, and what it runs.
struct Link {
    condition: HirExpr,
    body: Vec<HirStmt>,
}

impl Segmenter<'_> {
    /// Assemble `if (__state == 0) {arm0} else if (__state == 1) …`.
    pub(super) fn into_dispatch(mut self) -> HirStmt {
        self.chain(0..self.arms.len())
    }

    /// The chain over `arms`, the arms of each `try` among them gathered in one
    /// link.
    ///
    /// `__state` is always one of the enumerated indices, so the innermost link
    /// ends on a neutral `return` rather than fall through to the `while (true)`
    /// header, a back edge LLVM could not prove dead.
    fn chain(&mut self, arms: Range<usize>) -> HirStmt {
        let span = self.span;
        let mut otherwise = return_none(span);
        let mut end = arms.end;
        while end > arms.start {
            let link = match self.take_protected_ending_at(end) {
                Some(protected) => {
                    end = protected.arms.start;
                    Some(self.protected_link(protected))
                }
                None => {
                    end -= 1;
                    self.arm_link(end)
                }
            };
            if let Some(link) = link {
                otherwise = link.or_else(otherwise, span);
            }
        }
        otherwise
    }

    /// The outermost `try` left whose last arm is the one before `end`.
    fn take_protected_ending_at(&mut self, end: usize) -> Option<ProtectedArms> {
        let outermost = self.protected.iter().rposition(|p| p.arms.end == end)?;
        Some(self.protected.remove(outermost))
    }

    /// `if (__state == arm) { … }`, or nothing for an arm nothing goes to: a
    /// scratch one, drained into an inline block.
    fn arm_link(&mut self, arm: usize) -> Option<Link> {
        let body = mem::take(&mut self.arms[arm]);
        if body.is_empty() {
            if !self.graph.preds()[arm].is_empty() {
                self.report_drift("a state-transition target arm was left empty");
            }
            return None;
        }
        Some(Link {
            condition: self.state_is(CmpOp::Eq, arm),
            body,
        })
    }

    /// `if (first <= __state && __state <= last) { try { …chain… } catch … }`
    fn protected_link(&mut self, protected: ProtectedArms) -> Link {
        let condition = self.state_among(&protected.arms);
        let dispatch = self.chain(protected.arms);
        let guarded = HirStmtKind::TryCatch(HirTryCatchStmt {
            try_block: HirBlock::new(vec![dispatch], protected.span),
            catches: protected.catches,
            finally_block: None,
            rethrow: Default::default(),
        });
        Link {
            condition,
            body: vec![HirStmt::new(guarded, protected.span)],
        }
    }

    fn state_among(&mut self, arms: &Range<usize>) -> HirExpr {
        let from_the_first = self.state_is(CmpOp::GreaterEq, arms.start);
        let to_the_last = self.state_is(CmpOp::Less, arms.end);
        self.build_expr(
            self.span,
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(from_the_first),
                rhs: Box::new(to_the_last),
            }),
        )
    }

    /// `frame.__state <op> arm`
    fn state_is(&mut self, op: CmpOp, arm: usize) -> HirExpr {
        let span = self.span;
        let state = self
            .rewriter()
            .field_read(MACHINE_STATE_FIELD_INDEX, HirType::I64, span);
        let arm = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(arm as i128));
        self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(state),
                rhs: Box::new(arm),
                unified_ty: HirType::I64,
            }),
        )
    }
}

impl Link {
    /// `if (condition) { body } else otherwise`
    fn or_else(self, otherwise: HirStmt, span: Span) -> HirStmt {
        let is_if = matches!(otherwise.kind, HirStmtKind::If(_));
        let else_arm = match is_if {
            true => HirElse::ElseIf(Box::new(otherwise)),
            false => HirElse::Block(HirBlock::new(vec![otherwise], span)),
        };
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: self.condition,
                then_block: HirBlock::new(self.body, span),
                else_arm: Some(else_arm),
            }),
            span,
        )
    }
}
