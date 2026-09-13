//! Statement lowering — the structured walk that describes the function body to
//! the kernel builder one statement at a time, and the block assembly it
//! recurses through.
//!
//! Every control-flow construct the analysis models lands here as a *shape*; the
//! wiring itself is [`super::wire`]'s. Anything not modelled sets `bailed`,
//! which keeps every check in the whole function.

use axle_hir::{HirElse, HirStmtKind};

use axle_sema_kernel::graph::build::{Frontier, Jump, LoopPlan, Shape};

use crate::hir_analyses::relational::cfg::shape::Mode;
use crate::hir_analyses::relational::cfg::Cfg;
use crate::hir_analyses::relational::cfg_types::Payload;
use crate::hir_analyses::relational::terms::Term;

impl Cfg<'_> {
    pub(super) fn build_stmt(&mut self, kind: &mut HirStmtKind, entry: Frontier) -> Frontier {
        match kind {
            HirStmtKind::VariableDecl(d) => {
                if let Mode::Build = self.mode {
                    // A fresh binding: writing it drops any stale relation
                    // (there is none, but the discipline is uniform).
                    self.cur.writes.push(Term::Local(d.local.0));
                }
                if let Some(init) = d.init.as_mut() {
                    self.spine(init);
                    self.note_writes(init);
                    self.seed(Term::Local(d.local.0), init);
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
            HirStmtKind::Block(b) => self.build_block(b, entry),
            HirStmtKind::If(ifs) => {
                self.spine(&mut ifs.condition);
                self.note_writes(&ifs.condition);
                let cond = self.take_payload();
                let (then_at, else_at) = self.open_branch(&entry, cond);
                let payload = self.assume_payload(&ifs.condition, true);
                let then_entry = self.wire(&then_at, Shape::Leaf { payload });
                let mut exits = vec![self.build_block(&mut ifs.then_block, then_entry)];
                let payload = self.assume_payload(&ifs.condition, false);
                let else_entry = self.wire(&else_at, Shape::Leaf { payload });
                // With no `else`, the guard-false assumption *is* the arm: the
                // fall-through path is the one that proved the negation.
                exits.push(match ifs.else_arm.as_mut() {
                    Some(HirElse::Block(b)) => self.build_block(b, else_entry),
                    Some(HirElse::ElseIf(inner)) => self.build_stmt(&mut inner.kind, else_entry),
                    None => else_entry,
                });
                Frontier::union(&exits)
            }
            HirStmtKind::While(ws) => {
                self.spine(&mut ws.condition);
                self.note_writes(&ws.condition);
                let header = self.take_payload();
                // The ordinary exit carries the guard-false seed and flows into
                // a separate join node that `break` edges also target. Keeping
                // the join distinct from the guard-false assume is the soundness
                // of `break`: a `break` leaves with the guard still *true*, so
                // the join's meet must not inherit the guard-false fact — the
                // kernel wires the break edges past that node.
                let guard_false = self.assume_payload(&ws.condition, false);
                let guard_true = self.assume_payload(&ws.condition, true);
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
                // round's header in-state.
                let body_tail = self.build_block(&mut ws.body, body_entry);
                match opening {
                    Some(o) => self.close_loop(o, &body_tail),
                    None => Frontier::dead(),
                }
            }
            // `break` / `continue`: the builder edges the current frontier at
            // the innermost loop's exit join / header, and nothing in this block
            // flows past the jump. Outside any loop (malformed HIR) it refuses,
            // which bails.
            HirStmtKind::Break => self.wire(&entry, Shape::Jump(Jump::Break)),
            HirStmtKind::Continue => self.wire(&entry, Shape::Jump(Jump::Continue)),
            // A reclaim reads the slot the store beside it writes, so it poses
            // the same obligation and is recorded like any other access. No
            // `note_writes`: it rebinds no field and cannot relocate a buffer,
            // and raising `has_call` would cost the neighbouring store its own
            // elision.
            HirStmtKind::ReclaimSlot { place, .. } => {
                self.spine(place);
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            // Compiler-inserted cleanup / bulk-memory statements: they free /
            // drop a value or copy a buffer's elements — never rebinding a self
            // field, changing an integer relation, or carrying an index access
            // of their own. Transparent to the analysis: skip, threading the
            // flow unchanged. This keeps a reallocating method (`__growTo`'s
            // copy loop + owned-buffer free) modellable, so its
            // `data.length == cap` re-establishment can be verified.
            HirStmtKind::Free(_)
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. } => entry,
            // Real control flow the CFG does not model (`do`/`for`/`for-of`
            // loop, `try`, `synchronized`, `defer`, a super-call, a nested
            // item) — bail the function.
            _ => {
                self.bailed = true;
                entry
            }
        }
    }
}
