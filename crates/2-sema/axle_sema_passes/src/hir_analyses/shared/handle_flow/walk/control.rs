//! The walk through the forms that join paths: loops, `try`, and the
//! short-circuit operators.
//!
//! A loop body is walked twice, the second time from the state its back edge
//! carries — the fall-through end joined with every `continue` — and the state
//! after the loop joins every path leaving it: the condition failing (on entry
//! too, where the loop may run zero times) and every `break`. A body that
//! always leaves has no back edge, and no second iteration.

use std::mem;
use std::slice;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{Binding, HirExpr};
use axle_hir::stmt::{
    HirBlock, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirTryCatchStmt,
    HirWhileStmt,
};
use axle_hir::visitor::HirVisit;

use super::{DoubleConsume, LoopExits};
use crate::hir_analyses::shared::handle_flow::flow::{meet, Flow};

/// The two states a walked loop body hands back.
struct LoopBodyFlow {
    /// What the back edge carries: the fall-through end joined with every
    /// `continue`.
    back_edge: Option<Flow>,
    /// The join of every `break`.
    breaks: Option<Flow>,
}

impl DoubleConsume<'_> {
    /// `b` is read: a handle it held that was waiting on a reading is settled.
    /// Any reading counts — an `await`, a hand-over to a call, a copy, a
    /// return — because each leaves the handle with someone, and only a handle
    /// nothing touches again is abandoned.
    pub(super) fn read(&mut self, b: Binding) {
        for exits in &mut self.loops {
            exits.read.insert(b);
        }
        if let Some(flow) = self.state.as_mut() {
            flow.settle(b);
        }
    }

    /// After a loop: a handle its body reads may have been read on an
    /// iteration this walk does not tell apart from a zero-trip, so the paths
    /// that skip the body do not leave it unread.
    fn settle_loop_reads(&mut self) {
        let read = mem::take(&mut self.loop_read);
        if let Some(flow) = self.state.as_mut() {
            for b in read {
                flow.settle(b);
            }
        }
    }

    /// Walk a loop body with its early exits collected; the state its back
    /// edge carries, and the join of its `break`s.
    fn loop_body(&mut self, body: &HirBlock) -> LoopBodyFlow {
        self.loops.push(LoopExits::default());
        self.visit_block(body);
        let exits = self.loops.pop().unwrap_or_default();
        self.loop_read.extend(exits.read);
        LoopBodyFlow {
            back_edge: meet(self.state.take(), exits.continues),
            breaks: exits.breaks,
        }
    }

    pub(super) fn walk_while(&mut self, w: &HirWhileStmt) {
        let mut out = None;
        for _ in 0..2 {
            self.visit_expr(&w.condition);
            out = meet(out, self.state.clone());
            let body = self.loop_body(&w.body);
            out = meet(out, body.breaks);
            self.state = body.back_edge;
        }
        self.state = out;
        self.settle_loop_reads();
    }

    pub(super) fn walk_do_while(&mut self, dw: &HirDoWhileStmt) {
        let mut out = None;
        for _ in 0..2 {
            let body = self.loop_body(&dw.body);
            out = meet(out, body.breaks);
            self.state = body.back_edge;
            self.visit_expr(&dw.condition);
            out = meet(out, self.state.clone());
        }
        self.state = out;
        self.settle_loop_reads();
    }

    pub(super) fn walk_for(&mut self, fl: &HirForLoopStmt) {
        if let Some(init) = &fl.init {
            self.visit_stmt(init);
        }
        let mut out = None;
        for _ in 0..2 {
            // `for (;;)` leaves only through a `break`.
            if let Some(cond) = &fl.condition {
                self.visit_expr(cond);
                out = meet(out, self.state.clone());
            }
            let body = self.loop_body(&fl.body);
            out = meet(out, body.breaks);
            self.state = body.back_edge;
            if let Some(update) = &fl.update {
                self.visit_expr(update);
            }
        }
        self.state = out;
        self.settle_loop_reads();
    }

    pub(super) fn walk_for_of(&mut self, fo: &HirForOfStmt) {
        self.visit_expr(&fo.iterable);
        let mut out = self.state.clone();
        for _ in 0..2 {
            // Each iteration binds the element afresh.
            for &id in pattern_locals(&fo.pattern) {
                self.rebind(Binding::Local(id), None);
            }
            let body = self.loop_body(&fo.body);
            out = meet(out, meet(body.back_edge.clone(), body.breaks));
            self.state = body.back_edge;
        }
        self.state = out;
        self.settle_loop_reads();
    }

    /// A catch runs from a point the `try` reached, at the latest the state
    /// before it: the most a catch can assume drained.
    pub(super) fn walk_try(&mut self, tc: &HirTryCatchStmt) {
        let entry = self.state.clone();
        self.try_depth += 1;
        self.visit_block(&tc.try_block);
        self.try_depth -= 1;
        let mut out = self.state.take();
        for c in &tc.catches {
            self.state = entry.clone();
            if let Some(flow) = self.state.as_mut() {
                flow.forget_unread();
            }
            self.visit_block(&c.body);
            out = meet(out, self.state.take());
        }
        self.state = out;
        if let Some(finally) = &tc.finally_block {
            self.visit_block(finally);
        }
    }

    /// A value whose right side runs on one path only: `a && b`, `a ?? b`.
    pub(super) fn walk_short_circuit(&mut self, lhs: &HirExpr, rhs: &HirExpr) {
        self.visit_expr(lhs);
        let skipped = self.state.clone();
        self.visit_expr(rhs);
        self.state = meet(skipped, self.state.take());
    }
}

fn pattern_locals(pattern: &HirForPattern) -> &[LocalId] {
    match pattern {
        HirForPattern::Identifier(id) => slice::from_ref(id),
        HirForPattern::Destructure(ids) => ids,
    }
}
