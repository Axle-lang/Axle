//! The body's control flow as the pending-obligations engine reads it: a
//! launch opens an obligation, a plain `await` of its future settles it.
//!
//! Entry: the body, the launches' obligations and the futures that settle
//! them. Exit: a graph whose nodes carry those effects, or none when the body
//! has control flow the engine would misread.
//!
//! What is refused is exactly what a may-analysis cannot see: a `try`/`catch`
//! wires its handler from the try's entry and from nothing inside it, so a
//! launch inside the protected block would never reach the handler's state.
//! Everything else the descent models adds edges, never removes one.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, LocalId};

use axle_hir_facts::cfg::descent::{Descend, Part};
use axle_sema_kernel::dataflow::pending::{ExitKind, ObligationEffect, ObligationId};

/// What one node opens, settles, and how it leaves the body.
pub(super) struct NodeEffect {
    opened: Vec<ObligationId>,
    settled: Vec<ObligationId>,
    exit: ExitKind,
}

impl ObligationEffect for NodeEffect {
    fn opened(&self) -> &[ObligationId] {
        &self.opened
    }

    fn settled(&self) -> &[ObligationId] {
        &self.settled
    }

    fn exit_kind(&self) -> ExitKind {
        self.exit
    }
}

/// The tables that turn a node's source into its effect.
pub(super) struct JoinEffects<'a> {
    /// The obligation each joinable launch opens, by the `spawn` expression.
    pub(super) opened_by: &'a HashMap<HirNodeId, ObligationId>,
    /// The obligation a plain `await` of each future settles.
    pub(super) settled_by_awaiting: &'a HashMap<LocalId, ObligationId>,
}

impl JoinEffects<'_> {
    fn awaits_in(&self, expr: &HirExpr) -> Vec<ObligationId> {
        let mut awaits = Awaits::default();
        awaits.visit_expr(expr);
        awaits
            .futures
            .iter()
            .filter_map(|future| self.settled_by_awaiting.get(future).copied())
            .collect()
    }

    fn opened_in(&self, stmt: &HirStmt) -> Vec<ObligationId> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return Vec::new();
        };
        decl.init
            .as_ref()
            .and_then(|init| self.opened_by.get(&init.peel_casts().id))
            .copied()
            .into_iter()
            .collect()
    }

    /// The expression a statement evaluates at its own node, when it evaluates
    /// one the way a join can appear in.
    fn evaluated_by(stmt: &HirStmt) -> Option<&HirExpr> {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            return decl.init.as_ref();
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            return Some(expr);
        }
        if let HirStmtKind::Return(value) = &stmt.kind {
            return value.as_ref();
        }
        None
    }
}

impl Descend for JoinEffects<'_> {
    type Node = NodeEffect;

    fn node(&mut self, part: Part<'_>) -> NodeEffect {
        match part {
            Part::Stmt(stmt) => NodeEffect {
                opened: self.opened_in(stmt),
                settled: Self::evaluated_by(stmt)
                    .map(|expr| self.awaits_in(expr))
                    .unwrap_or_default(),
                exit: match matches!(stmt.kind, HirStmtKind::Throw(_)) {
                    true => ExitKind::Unwinding,
                    false => ExitKind::Normal,
                },
            },
            Part::Expr(expr) | Part::Tail(expr) => NodeEffect {
                opened: Vec::new(),
                settled: self.awaits_in(expr),
                exit: ExitKind::Normal,
            },
            Part::Synthetic => NodeEffect {
                opened: Vec::new(),
                settled: Vec::new(),
                exit: ExitKind::Normal,
            },
        }
    }

    fn admits(&mut self, stmt: &HirStmt) -> bool {
        !matches!(stmt.kind, HirStmtKind::TryCatch(_))
    }
}

/// The futures a plain `await` consumes on every path through an expression.
///
/// An `await` under a conditional value, a short-circuit's right operand, a
/// closure or a deferred block may not run, so the walk stops at each: a join
/// that is not provably executed settles nothing.
#[derive(Default)]
struct Awaits {
    futures: Vec<LocalId>,
}

impl HirVisit for Awaits {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.as_control_flow().is_some() {
            return;
        }
        match &expr.kind {
            HirExprKind::Await(awaited) => {
                if let HirExprKind::Local(future) = awaited.future.peel_casts().kind {
                    self.futures.push(future);
                }
            }
            HirExprKind::LogicBinary(logic) => {
                self.visit_expr(&logic.lhs);
                return;
            }
            HirExprKind::Closure(_) | HirExprKind::AsyncBlock(_) | HirExprKind::Spawn(_) => {
                return;
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
