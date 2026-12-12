//! Statement lowering — the structured walk that describes the function body to
//! the kernel builder one statement at a time, and the block assembly it
//! recurses through.
//!
//! Every control-flow construct the analysis models lands here as a *shape*; the
//! wiring itself is [`super::wire`]'s. The modelled set is `if` / `while` /
//! `for` / `for-of` / `do-while` / `break` / `continue`; the constructs that stay
//! unmodelled (`try`, `synchronized`, `defer`, a super-call, a nested item) set
//! `bailed`, which keeps every check in the whole function.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::{HirElse, HirForOfStmt, HirForPattern, HirStmtKind};

use axle_sema_kernel::graph::build::{Frontier, Jump, LoopPlan, Shape};

use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::{operand_affine, to_edge, GuardOutcome};
use crate::hir_analyses::relational::domain::terms::{Overwrite, Rel, Term};
use crate::hir_analyses::relational::graph::cfg_types::Payload;

impl Cfg<'_> {
    /// Describe one statement, threading the enclosing `for` loop's update so a
    /// `continue` inside runs it before the latch re-enters the header.
    ///
    /// The update is a parameter rather than a field of `Cfg` because a
    /// `continue` must reach the *real* node — the stamp flips its guard in
    /// place — and a field can only hand out a clone.
    pub(super) fn build_stmt(
        &mut self,
        kind: &mut HirStmtKind,
        entry: Frontier,
        mut update: Option<&mut HirExpr>,
    ) -> Frontier {
        match kind {
            HirStmtKind::VariableDecl(d) => {
                if self.mode.is_build() {
                    // A fresh binding: writing it drops any stale relation
                    // (there is none, but the discipline is uniform).
                    self.cur
                        .writes
                        .push(Overwrite::Binding(Term::Local(d.local.0)));
                }
                if let Some(init) = d.init.as_mut() {
                    self.spine(init);
                    self.note_writes(init);
                    self.seed(Term::Local(d.local.0), init.ty.int_kind(), init);
                }
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            HirStmtKind::Expression(e) => {
                self.spine(e);
                self.note_writes(e);
                self.seed_if_assign(e);
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            HirStmtKind::Return(opt) => {
                if let Some(e) = opt.as_mut() {
                    self.spine(e);
                    self.note_writes(e);
                }
                let payload = self.take_payload();
                self.wire(&entry, Shape::Terminator { payload })
            }
            // A `throw` diverges like `return` — a terminator that is also an
            // exit the invariant must hold at (it does: a guard throws before
            // any field rebind). Modelling it keeps a method with a bounds-guard
            // `throw` (`ArrayList.removeAt`) verifiable instead of bailing.
            HirStmtKind::Throw(throw) => {
                self.spine(&mut throw.value);
                self.note_writes(&throw.value);
                let payload = self.take_payload();
                self.wire(&entry, Shape::Terminator { payload })
            }
            HirStmtKind::Block(b) => self.build_block(b, entry, update),
            HirStmtKind::If(ifs) => {
                self.spine(&mut ifs.condition);
                self.note_writes(&ifs.condition);
                let cond = self.take_payload();
                let (then_at, else_at) = self.open_branch(&entry, cond);
                let payload = self.assume_payload(&ifs.condition, GuardOutcome::Holds);
                let then_entry = self.wire(&then_at, Shape::Leaf { payload });
                let mut exits =
                    vec![self.build_block(&mut ifs.then_block, then_entry, update.as_deref_mut())];
                let payload = self.assume_payload(&ifs.condition, GuardOutcome::Fails);
                let else_entry = self.wire(&else_at, Shape::Leaf { payload });
                // With no `else`, the guard-false assumption *is* the arm: the
                // fall-through path is the one that proved the negation.
                exits.push(match ifs.else_arm.as_mut() {
                    Some(HirElse::Block(b)) => {
                        self.build_block(b, else_entry, update.as_deref_mut())
                    }
                    Some(HirElse::ElseIf(inner)) => {
                        self.build_stmt(&mut inner.kind, else_entry, update.as_deref_mut())
                    }
                    None => else_entry,
                });
                Frontier::union(&exits)
            }
            HirStmtKind::While(ws) => {
                self.spine(&mut ws.condition);
                self.note_writes(&ws.condition);
                let header = self.take_payload();
                // The ordinary exit carries the guard-false seed into a separate join
                // node `break` edges also target. Keeping it distinct is the soundness
                // of `break`: a `break` leaves with the guard still *true*.
                let guard_false = self.assume_payload(&ws.condition, GuardOutcome::Fails);
                let guard_true = self.assume_payload(&ws.condition, GuardOutcome::Holds);
                let plan = LoopPlan {
                    header,
                    guard_true,
                    guard_false,
                    exit_join: Payload::default(),
                };
                let opening = self.open_loop(&entry, plan);
                let body_entry = match &opening {
                    Some(o) => o.body.clone(),
                    None => Frontier::dead(),
                };
                // The latch flows to the header, so a header guard is re-proven
                // each iteration and a body write's kill is seen on the next
                // round's header in-state. A `continue` inside targets this loop,
                // which has no update, so it shadows the enclosing `for`'s.
                let body_tail = self.build_block(&mut ws.body, body_entry, None);
                match opening {
                    Some(o) => self.close_loop(o, &body_tail),
                    None => Frontier::dead(),
                }
            }
            // `for (init; cond; update) { body }`: a pre-test loop whose update
            // runs after every completed iteration. `init` is wired before the
            // header; the header evaluates `cond` (continue re-enters there via
            // the builder); the latch leaves through an update node, and every
            // `continue` in the body runs that same update first (see
            // [`Self::emit_update`]). A body that never falls through wires no
            // latch, so the header is read as straight-line code from the init.
            HirStmtKind::ForLoop(f) => {
                let mut cur = entry;
                // `init` runs in the enclosing loop's context, before this loop's
                // own update exists — so it keeps the incoming update.
                if let Some(init) = f.init.as_mut() {
                    cur = self.build_stmt(&mut init.kind, cur, update.as_deref_mut());
                }
                if let Some(cond) = f.condition.as_mut() {
                    self.spine(cond);
                    self.note_writes(cond);
                }
                let header = self.take_payload();
                let (guard_true, guard_false) = match f.condition.as_ref() {
                    Some(cond) => {
                        let on_true = self.assume_payload(cond, GuardOutcome::Holds);
                        let on_false = self.assume_payload(cond, GuardOutcome::Fails);
                        (on_true, on_false)
                    }
                    // `for (;;)` — no test to prove on either edge.
                    None => (Payload::default(), Payload::default()),
                };
                let plan = LoopPlan {
                    header,
                    guard_true,
                    guard_false,
                    exit_join: Payload::default(),
                };
                let opening = self.open_loop(&cur, plan);
                let body_entry = match &opening {
                    Some(o) => o.body.clone(),
                    None => Frontier::dead(),
                };
                // The body runs this loop's update on any `continue` — passes the
                // real node, which the stamp flips in place.
                let body_tail = self.build_block(&mut f.body, body_entry, f.update.as_mut());
                // The fall-through runs the update once too; a `break` / `return`
                // leaves without it, as it must.
                let latch = self.emit_update(f.update.as_mut(), body_tail);
                match opening {
                    Some(o) => self.close_loop(o, &latch),
                    None => Frontier::dead(),
                }
            }
            // `for x of iterable { body }`. A range iterable (`0..n`) binds the
            // induction variable to `[lo, hi)`, which becomes the header's
            // guard-true; any other iterable binds a fresh value with no relation,
            // so only the loop *shape* is modelled and the bound comes from a
            // dominating guard. Either way the header is the widening point and a
            // `continue` re-enters it, matching codegen's `for-of` latch.
            HirStmtKind::ForOf(fs) => {
                self.spine(&mut fs.iterable);
                self.note_writes(&fs.iterable);
                // The loop variable is a fresh binding each iteration: any
                // relation an earlier round left on it is stale.
                match &fs.pattern {
                    HirForPattern::Identifier(v) => {
                        self.cur.writes.push(Overwrite::Binding(Term::Local(v.0)))
                    }
                    HirForPattern::Destructure(vs) => {
                        self.cur
                            .writes
                            .extend(vs.iter().map(|v| Overwrite::Binding(Term::Local(v.0))));
                    }
                }
                let header = self.take_payload();
                let guard_true = self.range_guard(fs);
                let plan = LoopPlan {
                    header,
                    guard_true,
                    guard_false: Payload::default(),
                    exit_join: Payload::default(),
                };
                let opening = self.open_loop(&entry, plan);
                let body_entry = match &opening {
                    Some(o) => o.body.clone(),
                    None => Frontier::dead(),
                };
                // No step: a `continue` here shadows the enclosing `for`'s update.
                let body_tail = self.build_block(&mut fs.body, body_entry, None);
                match opening {
                    Some(o) => self.close_loop(o, &body_tail),
                    None => Frontier::dead(),
                }
            }
            // `do { body } while (cond)`: the body runs before the condition, so
            // the header is a **post**-test — the body is entered from the
            // incoming frontier on the first iteration (no guard yet) and only the
            // latch re-enters through the header. The extra `pre` node makes that
            // first-iteration entry a real predecessor, so the body's merge keeps
            // the entry facts and never reads the guard-true assumption on the path
            // that did not test the condition. A `continue` lands on the header,
            // matching codegen's `do-while` `continue_target`.
            HirStmtKind::DoWhile(dw) => {
                let pre_payload = self.take_payload();
                let pre = self.wire(
                    &entry,
                    Shape::Leaf {
                        payload: pre_payload,
                    },
                );
                self.spine(&mut dw.condition);
                self.note_writes(&dw.condition);
                let header = self.take_payload();
                let guard_true = self.assume_payload(&dw.condition, GuardOutcome::Holds);
                let guard_false = self.assume_payload(&dw.condition, GuardOutcome::Fails);
                let plan = LoopPlan {
                    header,
                    guard_true,
                    guard_false,
                    exit_join: Payload::default(),
                };
                let opening = self.open_loop(&pre, plan);
                let body_entry = match &opening {
                    Some(o) => Frontier::union(&[pre, o.body.clone()]),
                    None => Frontier::dead(),
                };
                // No step: a `continue` here shadows the enclosing `for`'s update.
                let body_tail = self.build_block(&mut dw.body, body_entry, None);
                match opening {
                    Some(o) => self.close_loop(o, &body_tail),
                    None => Frontier::dead(),
                }
            }
            // `break` / `continue`: the builder edges the current frontier at
            // the innermost loop's exit join / header, and nothing in this block
            // flows past the jump. Outside any loop (malformed HIR) it refuses,
            // which bails. A `continue` in a `for` body first runs that loop's
            // update (see [`Self::emit_update`]); `update` is that loop's step,
            // `None` for the loops with no step.
            HirStmtKind::Break => self.wire(&entry, Shape::Jump(Jump::Break)),
            HirStmtKind::Continue => {
                let from = self.emit_update(update, entry);
                self.wire(&from, Shape::Jump(Jump::Continue))
            }
            // A reclaim reads the slot the store beside it writes, so it poses the
            // same obligation and is recorded as any access. No `note_writes`: it
            // rebinds no field, and `is_field_barrier` would cost the neighbouring store.
            HirStmtKind::ReclaimSlot { place, .. } => {
                self.spine(place);
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            // Compiler-inserted cleanup / bulk-memory statements free / drop a value or
            // copy buffer elements — never rebinding a self field, changing an integer
            // relation or carrying an index access. Transparent: skip, so a reallocating
            // method (`__growTo`) stays modellable and `data.length == cap` verifiable.
            HirStmtKind::Free(_)
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. } => entry,
            // Real control flow the CFG does not model (`try`, `synchronized`,
            // `defer`, a super-call, a nested item) — bail the function. These are
            // refused on **principle**, not shape: a handler body runs under a
            // state the raising edge does not describe, and enumerating rather than
            // wildcarding means a new `HirStmtKind` breaks compilation here until
            // it is classified (CONV-003).
            HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {
                self.bailed = true;
                entry
            }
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
    fn emit_update(&mut self, update: Option<&mut HirExpr>, from: Frontier) -> Frontier {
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
    fn range_guard(&mut self, fs: &HirForOfStmt) -> Payload {
        if !self.mode.is_build() {
            return Payload::default();
        }
        let HirForPattern::Identifier(v) = &fs.pattern else {
            return Payload::default();
        };
        let HirExprKind::RangeBinary(range) = &fs.iterable.kind else {
            return Payload::default();
        };
        let BindingWrites {
            locals: written_locals,
            params: written_params,
        } = fs.body.binding_writes();
        if written_locals.contains(v) {
            return Payload::default();
        }
        let binding = Term::Local(v.0);
        let mut payload = Payload::default();
        // `lo <= v`, with `lo = lt + loff`: `lt − v <= −loff`.
        if let Some((lt, loff)) = operand_affine(&range.lo, self.receiver) {
            if stable_term(lt, &written_locals, &written_params) {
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
            if stable_term(ht, &written_locals, &written_params) {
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

/// Whether a term is frozen across a loop body: the constant `0` always, a bare
/// `Local`/`Param` no write in the body touches — those are the only terms a
/// call cannot move. A field or a length is refused even with no visible write,
/// because the range evaluates it once and a call may change it in between.
fn stable_term(
    t: Term,
    written_locals: &HashSet<LocalId>,
    written_params: &HashSet<ParamId>,
) -> bool {
    match t {
        Term::Zero => true,
        Term::Local(id) => !written_locals.contains(&LocalId::new(id)),
        Term::Param(id) => !written_params.contains(&ParamId::new(id)),
        _ => false,
    }
}
