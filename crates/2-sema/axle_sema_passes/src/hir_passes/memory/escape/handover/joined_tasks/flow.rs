//! The body's control flow as the pending-obligations engine reads it: a
//! launch opens an obligation, a plain `await` of its future settles it.
//!
//! Entry: the body, the launches' obligations and the futures that settle
//! them. Exit: a graph whose nodes carry those effects, or none when the body
//! has control flow the engine would misread.
//!
//! A handler is entered from each point of its `try` that can raise, with what
//! is pending there: a launch that raises was refused and left no task, and a
//! lone `await` that raises has seen its task end.

use std::collections::HashMap;

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_pattern, HirVisit};

use axle_sema_facts::cfg::descent::{Descend, HandlerWiring, Part, RaisePoint};
use axle_sema_facts::cfg::unwind::carries_unwind_edge;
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
    const HANDLERS: HandlerWiring = HandlerWiring::FromEveryRaise;

    fn raises(&mut self, part: Part<'_>) -> RaisePoint {
        let raising = RaisingSites::of(part);
        if raising == 0 {
            return RaisePoint::Nowhere;
        }
        let effect = self.node(part);
        let launches = !effect.opened.is_empty();
        let awaits = !effect.settled.is_empty();
        match launches || (awaits && raising > 1) {
            // The task exists once nothing is left to raise, and a second
            // raising site may run ahead of the `await`.
            true => RaisePoint::BeforeItsEffect,
            false => RaisePoint::AfterItsEffect,
        }
    }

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
            // A pattern may never be tested, so it settles nothing.
            Part::Pattern(_) | Part::Synthetic => NodeEffect {
                opened: Vec::new(),
                settled: Vec::new(),
                exit: ExitKind::Normal,
            },
        }
    }
}

/// Counts the points of one node that can raise.
struct RaisingSites {
    count: usize,
}

impl RaisingSites {
    fn of(part: Part<'_>) -> usize {
        let mut sites = RaisingSites { count: 0 };
        match part {
            Part::Stmt(stmt) => {
                // Neither is an expression, and both raise by themselves.
                if let HirStmtKind::Throw(_) | HirStmtKind::SuperCall(_) = &stmt.kind {
                    sites.count += 1;
                }
                sites.visit_stmt(stmt);
            }
            Part::Expr(expr) | Part::Tail(expr) => sites.visit_expr(expr),
            Part::Pattern(pattern) => walk_hir_pattern(&mut sites, pattern),
            Part::Synthetic => {}
        }
        sites.count
    }
}

impl HirVisit for RaisingSites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.count += usize::from(carries_unwind_edge(expr));
        walk_hir_expr(self, expr);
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
        match &expr.kind {
            HirExprKind::Await(awaited) => {
                if let HirExprKind::Local(future) = awaited.future.peel_casts().kind {
                    self.futures.push(future);
                }
            }
            // Only the left operand of `&&` / `||` always runs.
            HirExprKind::LogicBinary(logic) => {
                self.visit_expr(&logic.lhs);
                return;
            }
            // A conditional value runs one arm, and a closure, a deferred block
            // or a launch runs later or elsewhere: nothing under them is a join
            // this path is sure to perform.
            HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Closure(_)
            | HirExprKind::Spawn(_) => return,
            // Every operand of these runs whenever the expression does.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::NewArray(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}
