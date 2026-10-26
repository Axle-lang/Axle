//! The forward walk that carries [`KnownValues`] through a function body and
//! records every float `/` `%` whose divisor is proven not zero where it is
//! evaluated.
//!
//! # Soundness shape
//!
//! A fact is added by a proof made at that point and removed by every write to
//! its binding, so the state at any node holds only what every path reaching it
//! agrees on:
//!
//! - **Branches** walk each arm from the state after the condition plus what the
//!   condition proves for that arm, and merge by intersection. An arm that ends
//!   in `return` / `throw` / `break` / `continue` never reaches the merge, so
//!   the other arm's state survives alone (`if (d == 0.0) { return; } 1.0 / d`).
//! - **Loops** start the body from the state before the loop with every binding
//!   the loop writes forgotten, and restore that same state afterwards: a
//!   back edge, a `break` and a `continue` all land on it, and none can carry a
//!   fact the body established late.
//! - **`try`** hands each handler the entry state minus what the `try` block
//!   writes, because a throw can leave it at any point.
//! - **Conditionally evaluated operands** (`&&` / `||` right side, `??` right
//!   side, `match` arms, ternary arms) merge by intersection with the path that
//!   skipped them.
//! - **Deferred and asynchronous bodies** run at a time the walk cannot place, so
//!   they see no facts and forget whatever they write.
//! - **Aliased bindings** (address taken, captured by a closure) never hold a
//!   fact.
//!
//! Which way "conservative" runs: every fact lost costs one guard that stays; a
//! fact kept wrongly drops a trap on a zero divisor, which is why each rule above
//! errs towards forgetting.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::query::control_flow::TailExpression;
use axle_hir::visitor::HirVisit;
use axle_hir::{
    HirBlock, HirConditional, HirDoWhileStmt, HirElse, HirExpr, HirForLoopStmt, HirForOfStmt,
    HirIfStmt, HirLogicBinary, HirNodeId, HirStmt, HirStmtKind, HirTryCatchStmt, HirType,
    HirVariableDecl, HirWhileStmt, LogicOp,
};

use axle_sema_kernel::interval::Interval;

use super::condition::{self, Truth};
use super::known::{KnownValues, Slot};
use super::proof;
use super::writes::{written_in_block, written_in_expr, written_in_stmt};

mod dispatch;

/// The walk over one function body.
pub(super) struct FlowWalk<'a> {
    known: KnownValues,
    aliased: &'a HashSet<Slot>,
    /// What `range` proved about the operand of an integer-to-float cast.
    ranges: &'a HashMap<HirNodeId, Interval>,
    proven: &'a mut HashSet<HirNodeId>,
}

impl<'a> FlowWalk<'a> {
    /// A walk that starts knowing nothing, records proven divisions into
    /// `proven` and never lets a binding in `aliased` hold a fact.
    pub(super) fn new(
        aliased: &'a HashSet<Slot>,
        ranges: &'a HashMap<HirNodeId, Interval>,
        proven: &'a mut HashSet<HirNodeId>,
    ) -> Self {
        Self {
            known: KnownValues::default(),
            aliased,
            ranges,
            proven,
        }
    }

    /// Record that each of `slots` holds a non-zero value from here on.
    fn assume_nonzero(&mut self, slots: &[Slot]) {
        for slot in slots {
            if !self.aliased.contains(slot) {
                self.known.mark_nonzero(*slot);
            }
        }
    }

    /// The bindings `cond` proves non-zero on the path where it evaluates to
    /// `outcome`. A condition that itself writes proves nothing: the comparison
    /// would read a binding the write has already changed.
    fn slots_when(&self, cond: &HirExpr, outcome: Truth) -> Vec<Slot> {
        let mut slots = Vec::new();
        if written_in_expr(cond).is_empty() {
            condition::nonzero_slots_when(cond, outcome, &self.known, &mut slots);
        }
        slots
    }

    /// Account for a store of `value` (`None` for a read-modify-write or an
    /// uninitialised declaration) into `slot` of type `slot_ty`.
    ///
    /// The stored value inherits its facts only when its type is the slot's own:
    /// a conversion the store performs implicitly is not one this proof
    /// followed.
    fn store(&mut self, slot: Slot, value: Option<&HirExpr>, slot_ty: &HirType) {
        let stored = value.filter(|v| v.ty == *slot_ty);
        let nonzero = stored.is_some_and(|v| proof::nonzero(v, &self.known, self.ranges));
        let sign = stored.and_then(|v| proof::const_sign(v, &self.known));
        self.known.kill(slot);
        if self.aliased.contains(&slot) {
            return;
        }
        if nonzero {
            self.known.mark_nonzero(slot);
        }
        if let Some(sign) = sign {
            self.known.set_sign(slot, sign);
        }
    }

    fn declare(&mut self, decl: &HirVariableDecl) {
        if let Some(init) = &decl.init {
            self.visit_expr(init);
        }
        self.store(Slot::Local(decl.local), decl.init.as_ref(), &decl.ty);
    }

    /// Whether `divisor` is proven not zero once converted to the division's
    /// result type. A float narrowing between the two could flush a tiny
    /// divisor to zero, so that pair is refused.
    fn divisor_is_proven(&self, result: &HirExpr, divisor: &HirExpr) -> bool {
        let narrowed = result.ty == HirType::F32 && divisor.ty == HirType::F64;
        !narrowed && proof::nonzero(divisor, &self.known, self.ranges)
    }

    fn branch(&mut self, branch: &HirIfStmt) {
        self.visit_expr(&branch.condition);
        let on_true = self.slots_when(&branch.condition, Truth::True);
        let on_false = self.slots_when(&branch.condition, Truth::False);
        // Both arms start from the state after the condition; the first arm's
        // end state is set aside while the second runs.
        let entry = self.known.clone();
        self.assume_nonzero(&on_true);
        self.visit_block(&branch.then_block);
        let then_end = mem::replace(&mut self.known, entry);
        self.assume_nonzero(&on_false);
        match &branch.else_arm {
            Some(HirElse::Block(block)) => self.visit_block(block),
            Some(HirElse::ElseIf(chained)) => self.visit_stmt(chained),
            None => {}
        }
        let else_exits = match &branch.else_arm {
            Some(HirElse::Block(block)) => leaves_block(block),
            Some(HirElse::ElseIf(_)) | None => false,
        };
        let then_exits = leaves_block(&branch.then_block);
        let else_end = mem::take(&mut self.known);
        self.known = if then_exits && !else_exits {
            else_end
        } else if else_exits && !then_exits {
            then_end
        } else {
            then_end.intersect(&else_end)
        };
    }

    fn while_loop(&mut self, stmt: &HirStmt, looped: &HirWhileStmt) {
        self.known.kill_all(&written_in_stmt(stmt));
        // The loop head state is where every back edge, `break` and `continue`
        // lands, so it is restored once the body has been walked.
        let head = self.known.clone();
        self.visit_expr(&looped.condition);
        let on_true = self.slots_when(&looped.condition, Truth::True);
        self.assume_nonzero(&on_true);
        self.visit_block(&looped.body);
        self.known = head;
    }

    fn do_while(&mut self, stmt: &HirStmt, looped: &HirDoWhileStmt) {
        self.known.kill_all(&written_in_stmt(stmt));
        let head = self.known.clone();
        self.visit_block(&looped.body);
        // A `continue` reaches the condition from anywhere in the body, so the
        // condition reads the head state, not the body's end state.
        self.known = head.clone();
        self.visit_expr(&looped.condition);
        self.known = head;
    }

    fn for_loop(&mut self, looped: &HirForLoopStmt) {
        if let Some(init) = &looped.init {
            self.visit_stmt(init);
        }
        let mut written = looped
            .condition
            .as_ref()
            .map(written_in_expr)
            .unwrap_or_default();
        if let Some(update) = &looped.update {
            written.extend(written_in_expr(update));
        }
        written.extend(written_in_block(&looped.body));
        self.known.kill_all(&written);
        let head = self.known.clone();
        if let Some(cond) = &looped.condition {
            self.visit_expr(cond);
            let on_true = self.slots_when(cond, Truth::True);
            self.assume_nonzero(&on_true);
        }
        self.visit_block(&looped.body);
        // The update runs after a `continue` as well, so it reads the head state.
        self.known = head.clone();
        if let Some(update) = &looped.update {
            self.visit_expr(update);
        }
        self.known = head;
    }

    fn for_of(&mut self, stmt: &HirStmt, looped: &HirForOfStmt) {
        self.visit_expr(&looped.iterable);
        self.known.kill_all(&written_in_stmt(stmt));
        let head = self.known.clone();
        self.visit_block(&looped.body);
        self.known = head;
    }

    fn attempt(&mut self, stmt: &HirStmt, attempt: &HirTryCatchStmt) {
        let entry = self.known.clone();
        self.visit_block(&attempt.try_block);
        // A throw leaves the `try` block at any point, so a handler may see any
        // prefix of its writes.
        let mut handler_entry = entry.clone();
        handler_entry.kill_all(&written_in_block(&attempt.try_block));
        for clause in &attempt.catches {
            self.known = handler_entry.clone();
            self.visit_block(&clause.body);
        }
        let mut after = entry;
        after.kill_all(&written_in_stmt(stmt));
        if let Some(finally) = &attempt.finally_block {
            self.known = after.clone();
            self.visit_block(finally);
        }
        self.known = after;
    }

    fn ternary(&mut self, cond: &HirConditional) {
        self.visit_expr(&cond.cond);
        let on_true = self.slots_when(&cond.cond, Truth::True);
        let on_false = self.slots_when(&cond.cond, Truth::False);
        let entry = self.known.clone();
        self.assume_nonzero(&on_true);
        self.visit_expr(&cond.then_expr);
        let then_end = mem::replace(&mut self.known, entry);
        self.assume_nonzero(&on_false);
        self.visit_expr(&cond.else_expr);
        self.known = then_end.intersect(&self.known);
    }

    fn short_circuit(&mut self, logic: &HirLogicBinary) {
        self.visit_expr(&logic.lhs);
        // The right side runs only when the left is true for `&&`, false for `||`.
        let on_run = self.slots_when(&logic.lhs, Truth::of(logic.op == LogicOp::And));
        let skipped = self.known.clone();
        self.assume_nonzero(&on_run);
        self.visit_expr(&logic.rhs);
        self.known = skipped.intersect(&self.known);
    }

    /// Walk `walk_branch` as an operand that may not run: whatever it writes is
    /// forgotten and whatever it proves is dropped at the merge.
    fn optionally(&mut self, walk_branch: impl FnOnce(&mut Self)) {
        let skipped = self.known.clone();
        walk_branch(self);
        self.known = skipped.intersect(&self.known);
    }

    /// Walk each of `items` from the same entry state and merge the end states
    /// by intersection — exactly one of them runs.
    fn alternatives<T>(&mut self, items: &[T], walk_one: impl Fn(&mut Self, &T)) {
        let entry = self.known.clone();
        let mut merged: Option<KnownValues> = None;
        for item in items {
            self.known = entry.clone();
            walk_one(self, item);
            merged = Some(match merged {
                Some(previous) => previous.intersect(&self.known),
                None => mem::take(&mut self.known),
            });
        }
        self.known = merged.unwrap_or(entry);
    }

    /// Walk `walk_body` with no facts, then restore the outer state minus what
    /// the body writes: the body runs at a time this walk cannot place.
    fn isolated(&mut self, written: HashSet<Slot>, walk_body: impl FnOnce(&mut Self)) {
        let mut outside = mem::take(&mut self.known);
        walk_body(self);
        outside.kill_all(&written);
        self.known = outside;
    }
}

/// Whether control cannot fall out of the end of `block`: it returns or throws
/// on every path, or its last statement jumps to a loop edge.
fn leaves_block(block: &HirBlock) -> bool {
    block.terminates(TailExpression::FallsThrough)
        || matches!(
            block.stmts.last().map(|stmt| &stmt.kind),
            Some(HirStmtKind::Break | HirStmtKind::Continue)
        )
}
