//! Statement lowering — the structured walk that describes the function body to
//! the kernel builder one statement at a time, and the block assembly it
//! recurses through.
//!
//! Every control-flow construct the analysis models lands here as a *shape*; the
//! wiring itself is [`super::wire`]'s and the loops' are [`super::loops`]'. The
//! modelled set is `if` / `while` / `for` / `for-of` / `do-while` / `break` /
//! `continue`; the constructs that stay unmodelled (`try`, `synchronized`,
//! `defer`, a super-call, a nested item) set `bailed`, which keeps every check
//! in the whole function.

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirElse, HirIfStmt, HirStmtKind, HirVariableDecl};

use axle_sema_kernel::graph::build::{Frontier, Jump, Shape};

use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::GuardOutcome;
use crate::hir_analyses::relational::domain::terms::{Overwrite, Term};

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
        update: Option<&mut HirExpr>,
    ) -> Frontier {
        match kind {
            HirStmtKind::VariableDecl(decl) => self.build_declaration(decl, entry),
            HirStmtKind::Expression(expression) => {
                self.spine(expression);
                self.note_writes(expression);
                self.seed_if_assign(expression);
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            HirStmtKind::Return(value) => {
                if let Some(value) = value.as_mut() {
                    self.spine(value);
                    self.note_writes(value);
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
            HirStmtKind::Block(block) | HirStmtKind::LeaveTry(block) => {
                self.build_block(block, entry, update)
            }
            HirStmtKind::If(branch) => self.build_if(branch, entry, update),
            HirStmtKind::While(looped) => self.build_while(looped, entry),
            HirStmtKind::ForLoop(looped) => self.build_for(looped, entry, update),
            HirStmtKind::ForOf(looped) => self.build_for_of(looped, entry),
            HirStmtKind::DoWhile(looped) => self.build_do_while(looped, entry),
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
}

impl Cfg<'_> {
    /// `let local = init;`: a fresh binding, seeded with the initialiser's
    /// relation when it has one.
    fn build_declaration(&mut self, decl: &mut HirVariableDecl, entry: Frontier) -> Frontier {
        if self.mode.is_build() {
            // Writing a fresh binding drops any stale relation (there is none,
            // but the discipline is uniform).
            self.cur
                .writes
                .push(Overwrite::Binding(Term::Local(decl.local.0)));
        }

        if let Some(init) = decl.init.as_mut() {
            self.spine(init);
            self.note_writes(init);
            self.seed(Term::Local(decl.local.0), init.ty.int_kind(), init);
        }

        let payload = self.take_payload();
        self.wire(&entry, Shape::Leaf { payload })
    }

    /// `if (cond) { then } else { … }`: the condition's guard holds on the
    /// `then` arm and fails on the other, and both arms join afterwards.
    fn build_if(
        &mut self,
        branch: &mut HirIfStmt,
        entry: Frontier,
        mut update: Option<&mut HirExpr>,
    ) -> Frontier {
        self.spine(&mut branch.condition);
        self.note_writes(&branch.condition);
        let condition = self.take_payload();
        let (then_at, else_at) = self.open_branch(&entry, condition);

        let payload = self.assume_payload(&branch.condition, GuardOutcome::Holds);
        let then_entry = self.wire(&then_at, Shape::Leaf { payload });
        let then_exit = self.build_block(&mut branch.then_block, then_entry, update.as_deref_mut());

        let payload = self.assume_payload(&branch.condition, GuardOutcome::Fails);
        let else_entry = self.wire(&else_at, Shape::Leaf { payload });

        // With no `else`, the guard-false assumption *is* the arm: the
        // fall-through path is the one that proved the negation.
        let else_exit = match branch.else_arm.as_mut() {
            Some(HirElse::Block(block)) => {
                self.build_block(block, else_entry, update.as_deref_mut())
            }
            Some(HirElse::ElseIf(inner)) => self.build_stmt(&mut inner.kind, else_entry, update),
            None => else_entry,
        };

        Frontier::union(&[then_exit, else_exit])
    }
}
