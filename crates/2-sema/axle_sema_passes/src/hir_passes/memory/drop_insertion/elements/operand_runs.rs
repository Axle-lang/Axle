//! The code an operand runs, asked by whoever holds an object while it is evaluated.
//!
//! ```text
//!  add(shelf.cells[0], shelf.change())
//!          │                  └── runs while the first argument is held, and replaces it
//!          └── the object in the slot, in hand until `add` returns
//! ```
//!
//! Entry: the operands evaluated after the one that is held. Exit: the bodies they call, or
//! `None` when one of them does something no body accounts for. `None` is the safe answer: the
//! object is then left where it is, a leak.

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirCallTarget, HirExpr, NodeEffect};
use axle_hir::stmt::{HirStmt, StmtSideEffect};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The walk of some operands, collecting the bodies they run.
pub(super) struct OperandRuns<'a> {
    callees: CalleeReturns<'a>,
    bodies: Vec<FunctionId>,
    /// Every step that could release an object is a body of `bodies`.
    is_known: bool,
}

impl<'a> OperandRuns<'a> {
    /// Every body evaluating `operands` may run. `None` when one of them stores, releases,
    /// launches, or calls what nobody can name.
    pub(super) fn bodies_run_by(
        operands: &[HirExpr],
        callees: CalleeReturns<'a>,
    ) -> Option<Vec<FunctionId>> {
        let mut runs = Self {
            callees,
            bodies: Vec::new(),
            is_known: true,
        };
        for operand in operands {
            runs.visit_expr(operand);
        }
        runs.is_known.then_some(runs.bodies)
    }

    fn note_call(&mut self, target: &HirCallTarget) {
        match self.callees.every_body_run_by(target) {
            Some(bodies) => self.bodies.extend(bodies),
            None => self.is_known = false,
        }
    }
}

impl HirVisit for OperandRuns<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match stmt.kind.side_effect() {
            StmtSideEffect::ThroughItsExpressions => {}
            StmtSideEffect::Releases(_)
            | StmtSideEffect::RunsBaseConstructor
            | StmtSideEffect::Synchronizes
            | StmtSideEffect::WritesElements { .. } => self.is_known = false,
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.kind.effect() {
            NodeEffect::Call(call) => self.note_call(&call.target),
            NodeEffect::ReadIndirect | NodeEffect::ReadField | NodeEffect::Pure => {}
            NodeEffect::Construct
            | NodeEffect::Release
            | NodeEffect::TaskRuntime
            | NodeEffect::Write
            | NodeEffect::AddressOf(_) => self.is_known = false,
        }
        walk_hir_expr(self, expr);
    }
}
