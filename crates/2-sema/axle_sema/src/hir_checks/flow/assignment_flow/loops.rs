//! Loops and loop exits of the assignment walk.
//!
//! A loop is read through [`LoopParts`]: which end of the cycle runs the test,
//! whether the test can end the loop, and where the update sits. The body's
//! `break` and `continue` carry the state they leave with to the loop's exit and
//! to its latch, so the update and a `do … while` test are read under every way
//! into the latch, and the code after the loop under every way out of it.
//!
//! ```text
//! cycle:  entry → test → body → latch(update, do-while test) → test …
//!                          │ continue ──► latch
//! exit:   the test's false arm, joined with every `break`
//! ```
//!
//! # One walk is the fixpoint
//!
//! The header is reached from the entry and from the latch. The assigned set
//! only grows along a path, so the latch never holds fewer keys than the entry,
//! and their meet is the entry state. The body is walked once, from it; the back
//! edge has nothing to add.
//!
//! A jump written in the test or the update is not this loop's: those parts are
//! walked outside its frame, so the jump reaches the enclosing loop, as
//! [`LoopParts`] says it does.

use std::hash::Hash;

use axle_hir::visitor::HirVisit;
use axle_hir_facts::cfg::loop_parts::{LoopExit, LoopParts, TestOrder};
use axle_sema_kernel::dataflow::must_assigned::MustAssigned;

use super::{AssignmentFacts, AssignmentFlow};

/// How control leaves a loop body early.
#[derive(Clone, Copy)]
pub(super) enum Jump {
    Break,
    Continue,
}

/// The states the early exits of one loop body carry to their targets.
pub(super) struct LoopJumps<K: Copy + Eq + Hash> {
    /// One state per `break`: each is a way out of the loop.
    breaks: Vec<MustAssigned<K>>,
    /// One state per `continue`: each is a way into the latch.
    continues: Vec<MustAssigned<K>>,
}

impl<K: Copy + Eq + Hash> Default for LoopJumps<K> {
    fn default() -> Self {
        Self {
            breaks: Vec::new(),
            continues: Vec::new(),
        }
    }
}

impl<F: AssignmentFacts> AssignmentFlow<F> {
    /// Walk one loop; the state after it is the meet of every way out.
    ///
    /// A loop with no way out leaves the header state in place: nothing after
    /// it runs, and that state is the one the walk held before the cycle.
    pub(super) fn visit_loop(&mut self, parts: LoopParts<'_>) {
        if let (Some(test), TestOrder::BeforeBody) = (parts.test, parts.order) {
            self.visit_expr(test);
        }
        let header = self.assigned.clone();
        let mut exits = Vec::new();
        if let (TestOrder::BeforeBody, LoopExit::ByTest) = (parts.order, parts.exit) {
            exits.push(header.clone());
        }

        self.loops.push(LoopJumps::default());
        self.visit_scope(parts.body);
        let jumps = self.loops.pop().unwrap_or_default();
        exits.extend(jumps.breaks);

        let mut into_the_latch = jumps.continues;
        if !parts.body.leaves_join() {
            into_the_latch.push(self.assigned.clone());
        }
        if let Some(latch) = MustAssigned::meet(into_the_latch) {
            self.assigned = latch;
            if let Some(update) = parts.update {
                self.visit_expr(update);
            }
            if let (Some(test), TestOrder::AfterBody) = (parts.test, parts.order) {
                self.visit_expr(test);
                if parts.exit == LoopExit::ByTest {
                    exits.push(self.assigned.clone());
                }
            }
        }
        self.assigned = MustAssigned::meet(exits).unwrap_or(header);
    }

    /// A `break` or `continue`: the state here reaches the innermost loop's
    /// exit or latch. Outside every loop it reaches nothing — the jump is
    /// refused by `break_continue`.
    pub(super) fn leave_loop(&mut self, jump: Jump) {
        let state = self.assigned.clone();
        if let Some(target) = self.loops.last_mut() {
            match jump {
                Jump::Break => target.breaks.push(state),
                Jump::Continue => target.continues.push(state),
            }
        }
    }
}
