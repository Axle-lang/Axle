//! The mandatory half: write down which allocations outlive their scope.
//!
//! Entry invariant: every `HeapAlloc` and every `Closure` carries
//! [`AllocEscape::Unproven`]. Exit invariant: none does — each carries
//! `Escapes`, `SharesAHeapSlot`, `OutlivesItsSlot` or `Confined`, and every
//! consumer reads the same answer whatever else the schedule ran.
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
//! bodies the promotion skips, too: a machine cannot be *promoted* (a
//! stack slot dies at every suspend-return) but its allocations still either
//! outlive the scope or do not, and `drop_insertion` needs that answer there
//! most of all.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::visitor::HirVisitMut;

use super::collector::EscapeSets;

/// Stamp every allocation and closure in one body from the escape sets the
/// collector produced for it.
pub(super) struct EscapeStamper {
    sets: EscapeSets,
    /// The objects one release serves with one made elsewhere
    /// ([`super::one_tier`]).
    beside_one_made_elsewhere: HashSet<HirNodeId>,
}

impl EscapeStamper {
    pub(super) fn new(sets: EscapeSets, beside_one_made_elsewhere: HashSet<HirNodeId>) -> Self {
        Self {
            sets,
            beside_one_made_elsewhere,
        }
    }

    /// The verdict for one node — the single place the sets are read, so the
    /// allocation and the closure cannot come out of them differently.
    fn verdict(&self, id: HirNodeId) -> AllocEscape {
        if self.sets.escapes.contains(&id) {
            return AllocEscape::Escapes;
        }
        // Asked first: a value that outlives its slot may still move to the
        // arena, and one that shares its release with another owner's object may not.
        if self.beside_one_made_elsewhere.contains(&id) {
            return AllocEscape::SharesAHeapSlot;
        }
        match self.sets.off_the_stack.contains(&id) {
            true => AllocEscape::OutlivesItsSlot,
            false => AllocEscape::Confined,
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
