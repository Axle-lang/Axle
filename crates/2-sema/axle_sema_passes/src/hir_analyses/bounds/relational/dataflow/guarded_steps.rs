//! The increments a counted loop's own header keeps from wrapping.
//!
//! Role: the one structural proof, besides a type wide enough to never wrap, that
//! lets [`super::nonneg`] keep a counter non-negative across `i += 1`. In
//! `while (i < n) { …; i += 1 }` the step runs only after the header found
//! `i < n`, nothing else in the loop writes `i`, and `n` is compared in `i`'s own
//! width — so `i` was at most the type's maximum minus one and the step cannot
//! leave the window, whatever that width is.
//!
//! Entry: a function body. Exit: the node ids of the step expressions proven this
//! way. The shape and its wrap question
//! ([`CountedShape::reaches_limit_before_wrapping`]) are
//! [`axle_sema_facts::loops::counted`]'s answers; this module only records the
//! steps that answer yes.

use std::cell::OnceCell;
use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::loops::counted::{self, CountedShape};
use axle_sema_facts::place::addr_taken::{self, AddressTaken};

/// The step expressions of a function that cannot wrap their counter.
pub(super) struct GuardedSteps {
    sites: HashSet<HirNodeId>,
}

impl GuardedSteps {
    /// The guarded steps of `body`, nested loops included.
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut scan = Scan::over(body);
        scan.visit_block(body);
        Self { sites: scan.sites }
    }

    /// Whether `expr` is a step the loop header guards.
    pub(super) fn guards(&self, expr: &HirExpr) -> bool {
        self.sites.contains(&expr.id)
    }
}

struct Scan<'a> {
    body: &'a HirBlock,
    /// The bindings of [`Self::body`] whose address is taken, collected at the
    /// first loop: a body without one never asks.
    address_taken: OnceCell<AddressTaken>,
    sites: HashSet<HirNodeId>,
}

impl<'a> Scan<'a> {
    /// A scan of `body` that has met no loop.
    fn over(body: &'a HirBlock) -> Self {
        Self {
            body,
            address_taken: OnceCell::new(),
            sites: HashSet::new(),
        }
    }

    fn address_taken(&self) -> &AddressTaken {
        self.address_taken
            .get_or_init(|| addr_taken::collect(self.body))
    }

    /// Records `step` when `shape` makes it wrap-free.
    fn note(&mut self, shape: Option<CountedShape<'_>>, step: Option<&HirExpr>) {
        let (Some(shape), Some(step)) = (shape, step) else {
            return;
        };
        if shape.reaches_limit_before_wrapping() {
            self.record(step);
        }
    }

    /// Keys the site by node id, which only a node a minter issued can be: the
    /// synthetic id is shared by every unminted node, so recording it would make
    /// [`GuardedSteps::guards`] answer for all of them and hide their writes.
    fn record(&mut self, step: &HirExpr) {
        if !step.id.names_one_node() {
            return;
        }
        self.sites.insert(step.id);
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::While(w) = &stmt.kind {
            let step = counted::trailing_step(&w.body).map(|(step, _)| step);
            let shape = counted::of_while(w, self.address_taken());
            self.note(shape, step);
        }
        if let HirStmtKind::ForLoop(fl) = &stmt.kind {
            let shape = counted::of_for(fl, self.address_taken());
            self.note(shape, fl.update.as_ref());
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExprKind;

    use super::*;

    const MINTED: u32 = 7;

    fn step_with(id: HirNodeId) -> HirExpr {
        HirExpr::new(id, Span::dummy(), HirType::I64, HirExprKind::IntLiteral(1))
    }

    #[test]
    fn test_guarded_steps_record_refuses_the_synthetic_id() {
        let body = HirBlock::default();
        let mut scan = Scan::over(&body);
        scan.record(&step_with(HirNodeId::SYNTHETIC));
        let guarded = GuardedSteps { sites: scan.sites };
        assert!(!guarded.guards(&step_with(HirNodeId::SYNTHETIC)));
    }

    #[test]
    fn test_guarded_steps_record_keeps_a_minted_id() {
        let body = HirBlock::default();
        let mut scan = Scan::over(&body);
        scan.record(&step_with(HirNodeId::new(MINTED)));
        let guarded = GuardedSteps { sites: scan.sites };
        assert!(guarded.guards(&step_with(HirNodeId::new(MINTED))));
    }
}
