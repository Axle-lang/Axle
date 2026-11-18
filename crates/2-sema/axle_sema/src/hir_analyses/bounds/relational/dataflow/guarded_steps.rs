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
//! way. The shape itself is [`axle_hir_facts::loops::counted`]'s answer; this
//! module adds only the two conditions the shape leaves to its consumer — a unit
//! step and a header compared in the counter's own type.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirNodeId, HirStmt, HirStmtKind};

use axle_hir_facts::loops::counted::{self, CountedShape};
use axle_hir_facts::place::addr_taken::{self, AddressTaken};

/// The step expressions of a function that cannot wrap their counter.
pub(super) struct GuardedSteps {
    sites: HashSet<HirNodeId>,
}

impl GuardedSteps {
    /// The guarded steps of `body`, nested loops included.
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut scan = Scan {
            address_taken: addr_taken::collect(body),
            sites: HashSet::new(),
        };
        scan.visit_block(body);
        Self { sites: scan.sites }
    }

    /// Whether `expr` is a step the loop header guards.
    pub(super) fn guards(&self, expr: &HirExpr) -> bool {
        self.sites.contains(&expr.id)
    }
}

struct Scan {
    address_taken: AddressTaken,
    sites: HashSet<HirNodeId>,
}

impl Scan {
    /// Records `step` when `shape` makes it wrap-free.
    ///
    /// A step of more than one needs the limit to sit a whole step below the
    /// window's top, which the header does not say; a header compared in a wider
    /// type than the counter says nothing about the counter's own maximum.
    fn note(&mut self, shape: Option<CountedShape<'_>>, step: Option<&HirExpr>) {
        let (Some(shape), Some(step)) = (shape, step) else {
            return;
        };
        if shape.step == 1 && shape.compare_ty == shape.induction_ty {
            self.sites.insert(step.id);
        }
    }
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::While(w) = &stmt.kind {
            let step = counted::trailing_step(&w.body).map(|(step, _)| step);
            self.note(counted::of_while(w, &self.address_taken), step);
        }
        if let HirStmtKind::ForLoop(fl) = &stmt.kind {
            let shape = counted::of_for(fl, &self.address_taken);
            self.note(shape, fl.update.as_ref());
        }
        walk_hir_stmt(self, stmt);
    }
}
