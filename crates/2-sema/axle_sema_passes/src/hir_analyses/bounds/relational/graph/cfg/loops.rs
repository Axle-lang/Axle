//! Loop lowering — the shapes `while`, `for`, `for-of` and `do-while` take in
//! the graph, and the `for` update they share with `continue`.
//!
//! Entry: the loop statement and the frontier before it. Exit: the frontier
//! after the loop — dead when the builder refused it or the body never leaves.
//! Every loop opens a header the kernel builder widens, and closes with the
//! body's latch edge back to it.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{
    HirBoundsPrecheck, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirWhileStmt,
};

use axle_sema_kernel::graph::build::{Frontier, LoopOpening, LoopPlan, Shape};

use super::shape::Mode;
use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::{operand_affine, to_edge, GuardOutcome};
use crate::hir_analyses::relational::domain::terms::{Overwrite, Rel, Term};
use crate::hir_analyses::relational::graph::cfg_types::Payload;
use crate::hir_analyses::relational::graph::record::build_precheck_rec;

impl Cfg<'_> {
    /// `while (cond) { body }`: a pre-test loop with no update, so a `continue`
    /// inside shadows the enclosing `for`'s.
    pub(super) fn build_while(&mut self, looped: &mut HirWhileStmt, entry: Frontier) -> Frontier {
        self.spine(&mut looped.condition);
        self.note_writes(&looped.condition);
        let header = self.take_payload();

        // The ordinary exit carries the guard-false seed into a separate join
        // node `break` edges also target. Keeping it distinct is the soundness
        // of `break`: a `break` leaves with the guard still *true*.
        let plan = LoopPlan {
            header,
            guard_true: self.assume_payload(&looped.condition, GuardOutcome::Holds),
            guard_false: self.assume_payload(&looped.condition, GuardOutcome::Fails),
            exit_join: Payload::default(),
        };

        // The latch flows to the header, so a header guard is re-proven each
        // iteration and a body write's kill is seen on the next round's header
        // in-state.
        let opening = self.open_loop(&entry, plan);
        let body_entry = Self::body_entry_of(&opening);
        let body_tail = self.build_block(&mut looped.body, body_entry, None);

        self.close_opened(opening, &body_tail)
    }

    /// `for (init; cond; update) { body }`: a pre-test loop whose update runs
    /// after every completed iteration. `init` is wired before the header; the
    /// header evaluates `cond` (continue re-enters there via the builder); the
    /// latch leaves through an update node, and every `continue` in the body
    /// runs that same update first (see [`Self::emit_update`]). A body that
    /// never falls through wires no latch, so the header is read as
    /// straight-line code from the init.
    ///
    /// `update` is the enclosing `for`'s step, which `init` runs under: the
    /// loop's own update does not exist yet there.
    pub(super) fn build_for(
        &mut self,
        looped: &mut HirForLoopStmt,
        entry: Frontier,
        update: Option<&mut HirExpr>,
    ) -> Frontier {
        let mut current = entry;

        if let Some(init) = looped.init.as_mut() {
            current = self.build_stmt(&mut init.kind, current, update);
        }

        // The restated guards run once, after `init` and before the first test,
        // so they are judged under the state `init` leaves.
        current = self.prechecks_leaf(&mut looped.bounds_prechecks, current);

        if let Some(condition) = looped.condition.as_mut() {
            self.spine(condition);
            self.note_writes(condition);
        }

        let header = self.take_payload();
        let (guard_true, guard_false) = match looped.condition.as_ref() {
            Some(condition) => (
                self.assume_payload(condition, GuardOutcome::Holds),
                self.assume_payload(condition, GuardOutcome::Fails),
            ),
            // `for (;;)` — no test to prove on either edge.
            None => (Payload::default(), Payload::default()),
        };
        let plan = LoopPlan {
            header,
            guard_true,
            guard_false,
            exit_join: Payload::default(),
        };

        let opening = self.open_loop(&current, plan);
        let body_entry = Self::body_entry_of(&opening);

        // The body runs this loop's update on any `continue`: it gets the real
        // node, which the stamp flips in place.
        let body_tail = self.build_block(&mut looped.body, body_entry, looped.update.as_mut());

        // The fall-through runs the update once too; a `break` / `return`
        // leaves without it, as it must.
        let latch = self.emit_update(looped.update.as_mut(), body_tail);

        self.close_opened(opening, &latch)
    }

    /// `for x of iterable { body }`. A range iterable (`0..n`) binds the
    /// induction variable to `[lo, hi)`, which becomes the header's
    /// guard-true; any other iterable binds a fresh value with no relation, so
    /// only the loop *shape* is modelled and the bound comes from a dominating
    /// guard. Either way the header is the widening point and a `continue`
    /// re-enters it, matching codegen's `for-of` latch.
    pub(super) fn build_for_of(&mut self, looped: &mut HirForOfStmt, entry: Frontier) -> Frontier {
        self.spine(&mut looped.iterable);
        self.note_writes(&looped.iterable);

        // The loop variable is a fresh binding each iteration: any relation an
        // earlier round left on it is stale.
        match &looped.pattern {
            HirForPattern::Identifier(local) => self
                .cur
                .writes
                .push(Overwrite::Binding(Term::Local(local.0))),
            HirForPattern::Destructure(locals) => self.cur.writes.extend(
                locals
                    .iter()
                    .map(|local| Overwrite::Binding(Term::Local(local.0))),
            ),
        }

        let header = self.take_payload();
        let plan = LoopPlan {
            header,
            guard_true: self.range_guard(looped),
            guard_false: Payload::default(),
            exit_join: Payload::default(),
        };

        let opening = self.open_loop(&entry, plan);
        let body_entry = Self::body_entry_of(&opening);
        let body_tail = self.build_block(&mut looped.body, body_entry, None);

        self.close_opened(opening, &body_tail)
    }

    /// `do { body } while (cond)`: the body runs before the condition, so the
    /// header is a **post**-test — the body is entered from the incoming
    /// frontier on the first iteration (no guard yet) and only the latch
    /// re-enters through the header.
    ///
    /// The extra `pre` node makes that first-iteration entry a real
    /// predecessor, so the body's merge keeps the entry facts and never reads
    /// the guard-true assumption on the path that did not test the condition. A
    /// `continue` lands on the header, matching codegen's `do-while`
    /// `continue_target`.
    pub(super) fn build_do_while(
        &mut self,
        looped: &mut HirDoWhileStmt,
        entry: Frontier,
    ) -> Frontier {
        let payload = self.take_payload();
        let pre = self.wire(&entry, Shape::Leaf { payload });

        self.spine(&mut looped.condition);
        self.note_writes(&looped.condition);
        let header = self.take_payload();
        let plan = LoopPlan {
            header,
            guard_true: self.assume_payload(&looped.condition, GuardOutcome::Holds),
            guard_false: self.assume_payload(&looped.condition, GuardOutcome::Fails),
            exit_join: Payload::default(),
        };

        let opening = self.open_loop(&pre, plan);
        let body_entry = match &opening {
            Some(opening) => Frontier::union(&[pre, opening.body.clone()]),
            None => Frontier::dead(),
        };
        let body_tail = self.build_block(&mut looped.body, body_entry, None);

        self.close_opened(opening, &body_tail)
    }

    /// Record the guards a loop restates before its first test, each posed as the
    /// access at the last index the loop reaches (Build only; Stamp drops them
    /// through [`Self::drop_discharged_prechecks`]).
    ///
    /// Every precheck takes a sequence number, recorded or not, as an access
    /// does, so the numbering never depends on which shapes were understood.
    pub(super) fn note_prechecks(&mut self, prechecks: &[HirBoundsPrecheck]) {
        if !self.mode.is_build() {
            return;
        }

        for precheck in prechecks {
            let seq = self.access_ix;
            if let Some(rec) = build_precheck_rec(&mut self.keys, precheck, seq, self.receiver) {
                self.cur.accesses.push(rec);
            }
            self.access_ix += 1;
        }
    }

    /// Remove the restated guards the solver proved, keyed by the receiver node
    /// like an access: one that sits on a path the solver never proved stays.
    pub(super) fn drop_discharged_prechecks(&self, prechecks: &mut Vec<HirBoundsPrecheck>) {
        if let Mode::Stamp = self.mode {
            prechecks.retain(|precheck| !self.elide_nodes.contains(&precheck.receiver.id));
        }
    }

    /// A loop's preheader checks, each judged once on a node of its own before
    /// the loop's first test; the frontier passes through unchanged when there
    /// are none.
    fn prechecks_leaf(
        &mut self,
        prechecks: &mut Vec<HirBoundsPrecheck>,
        current: Frontier,
    ) -> Frontier {
        if prechecks.is_empty() {
            return current;
        }
        self.note_prechecks(prechecks);
        self.drop_discharged_prechecks(prechecks);
        let payload = self.take_payload();
        self.wire(&current, Shape::Leaf { payload })
    }

    /// Where the body of an opened loop starts: nowhere when the builder
    /// refused the loop.
    fn body_entry_of(opening: &Option<LoopOpening>) -> Frontier {
        match opening {
            Some(opening) => opening.body.clone(),
            None => Frontier::dead(),
        }
    }

    /// Close the loop behind the body's `latch`; a loop the builder refused
    /// leaves nothing after it.
    fn close_opened(&mut self, opening: Option<LoopOpening>, latch: &Frontier) -> Frontier {
        match opening {
            Some(opening) => self.close_loop(opening, latch),
            None => Frontier::dead(),
        }
    }

    /// Emit a `for` loop's update as a node so every path that completes an
    /// iteration runs it exactly once before the latch — the fall-through and
    /// each `continue` alike. A `break` / `return` leaves without it.
    ///
    /// The caller passes the **real** update node, not a clone: the stamp phase
    /// flips its guard in place, and a clone would take the write with it.
    ///
    /// Absent from the graph, a `continue` would skip the update and re-enter the
    /// header with a value the guard no longer describes: for `for (i = 0; i <= n;
    /// i++)`, the pre-increment `i` re-tests `i <= n`, so an iteration that set
    /// `i = n` and continued reads `a[n]` — a bound the modeller held on every
    /// iteration while it broke at once. Running the update on the continue path is
    /// what keeps the header's guard a proof of the body's access.
    pub(super) fn emit_update(&mut self, update: Option<&mut HirExpr>, from: Frontier) -> Frontier {
        let Some(update) = update else {
            return from;
        };
        self.spine(update);
        self.note_writes(update);
        self.seed_if_assign(update);
        let payload = self.take_payload();
        self.wire(&from, Shape::Leaf { payload })
    }

    /// The bounds a `for v of lo..hi` binds to its induction variable, as the
    /// header's guard-true edges: `lo <= v < hi` (exclusive) or `lo <= v <= hi`
    /// (inclusive). `Build` only, like every assume payload.
    ///
    /// The gate is the range's **once-ness**: `lo` and `hi` are evaluated once,
    /// at loop entry, so the seed is a proof only while their terms cannot move
    /// between iterations. A rebind of `v` snaps the binding off the range (the
    /// written value is one the range no longer controls); a term that is not a
    /// bare `Local`/`Param` unmodified in the body (a field, a length) is dropped
    /// even when the body looks inert, because a **call** can move it behind the
    /// analysis and `v < hi_at_entry` read as `v < hi_now` is then a fact the
    /// loop never held — the one direction that elides a real out-of-bounds read.
    /// A dropped edge keeps its check.
    fn range_guard(&mut self, looped: &HirForOfStmt) -> Payload {
        if !self.mode.is_build() {
            return Payload::default();
        }
        let HirForPattern::Identifier(v) = &looped.pattern else {
            return Payload::default();
        };
        let HirExprKind::RangeBinary(range) = &looped.iterable.kind else {
            return Payload::default();
        };
        let writes = looped.body.binding_writes();
        if writes.locals.contains(v) {
            return Payload::default();
        }
        let binding = Term::Local(v.0);
        let mut payload = Payload::default();
        // `lo <= v`, with `lo = lt + loff`: `lt − v <= −loff`.
        if let Some((lt, loff)) = operand_affine(&range.lo, self.receiver) {
            if lt.frozen_across(&writes) {
                if let Some(edge) = to_edge(
                    &mut self.keys,
                    Rel {
                        hi: lt,
                        lo: binding,
                        c: -loff,
                    },
                ) {
                    payload.assume.push(edge);
                }
            }
        }
        // `v <= hi` (inclusive) / `v <= hi − 1` (exclusive), with `hi = ht + hoff`:
        // `v − ht <= hoff` (inclusive) / `v − ht <= hoff − 1` (exclusive).
        if let Some((ht, hoff)) = operand_affine(&range.hi, self.receiver) {
            if ht.frozen_across(&writes) {
                let c = if range.inclusive { hoff } else { hoff - 1 };
                if let Some(edge) = to_edge(
                    &mut self.keys,
                    Rel {
                        hi: binding,
                        lo: ht,
                        c,
                    },
                ) {
                    payload.assume.push(edge);
                }
            }
        }
        payload
    }
}
