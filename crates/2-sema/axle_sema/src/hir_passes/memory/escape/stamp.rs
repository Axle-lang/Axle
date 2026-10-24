//! The mandatory half: write down which allocations outlive their scope.
//!
//! Entry invariant: every `HeapAlloc` and every `Closure` carries
//! [`AllocEscape::Unproven`]. Exit invariant: none does — each carries
//! `Escapes` or `Confined`, and every consumer reads the same answer whatever
//! else the schedule ran.
//!
//! # Why this is not the promotion
//!
//! Turning a confined `HeapAlloc` into a `StackAlloc` is an optimisation, and
//! an optimisation left out must leave a correct program. Reading the rewrite
//! *as* the fact makes that impossible: a surviving `HeapAlloc` means "escaped"
//! only when the promotion ran. Neither reading is safe to guess — registering
//! a scope-exit release for every survivor double-frees the escaping ones, and
//! registering none leaks the confined ones.
//!
//! So the analysis runs at every level and the promotion does not. It runs on
//! bodies the promotion skips, too: an `async` body cannot be *promoted* (a
//! stack slot dies at every suspend-return) but its allocations still either
//! outlive the scope or do not, and `drop_insertion` needs that answer there
//! most of all.

use std::collections::HashSet;

use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::{AllocEscape, HirExpr, HirExprKind, HirNodeId, HirVisitMut};

/// Stamp every allocation and closure in one body from the escape set the
/// collector produced for it.
pub(super) struct EscapeStamper {
    escaped: HashSet<HirNodeId>,
}

impl EscapeStamper {
    pub(super) fn new(escaped: HashSet<HirNodeId>) -> Self {
        Self { escaped }
    }

    /// The verdict for one node — the single place the set is read, so the
    /// allocation and the closure cannot come out of it differently.
    fn verdict(&self, id: HirNodeId) -> AllocEscape {
        if self.escaped.contains(&id) {
            AllocEscape::Escapes
        } else {
            AllocEscape::Confined
        }
    }
}

impl HirVisitMut for EscapeStamper {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let verdict = self.verdict(expr.id);
        match &mut expr.kind {
            // Only the *heap* form carries a question. A `StackAlloc` or an
            // `ArenaAlloc` at this point was placed there by lowering, not by a
            // promotion, and its tier already answers.
            HirExprKind::HeapAlloc(alloc) => alloc.set_escape(verdict),
            HirExprKind::Closure(closure) => closure.set_escape(verdict),
            _ => {}
        }
    }
}
