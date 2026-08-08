//! Statement routing for the retargeting walk.
//!
//! One arm per `HirStmtKind`: the block-bearing kinds recurse structurally so
//! the guard set entering each sub-block is the one that actually dominates it
//! (a `while` header dominates its body, a `do-while` condition does not, a
//! `defer` body is dominated by nothing); every leaf hands expression descent to
//! [`super::ExprWalk`].
//!
//! Split from [`super`] because it is the one place the walk's *shape*
//! decisions live — [`super::Lower`]'s other methods carry the guard algebra and
//! the retarget itself.

use axle_hir::visitor::walk_hir_stmt_mut;
use axle_hir::{HirElse, HirStmt, HirStmtKind};

use super::kill::{assigned_bindings, invalidates_all_guards};
use super::{ExprWalk, LenGuard, Lower};

impl Lower<'_> {
    /// Route each statement under the guards that dominate it.
    ///
    /// Exhaustive: this rewrite turns a null-returning call into a raw unchecked
    /// access, so a statement kind that reaches the leaf arm without its own
    /// sub-blocks having been given the right guard set would retarget under a
    /// guard that does not hold there. A new `HirStmtKind` must be placed here
    /// explicitly rather than inherit the leaf treatment.
    pub(super) fn stmt(&mut self, s: &mut HirStmt, guards: &[LenGuard]) {
        match &mut s.kind {
            HirStmtKind::If(iff) => {
                self.expr(&mut iff.condition, guards);
                let then_guards = self.extend(guards, &iff.condition);
                self.block(&mut iff.then_block, &then_guards);
                match &mut iff.else_arm {
                    Some(HirElse::Block(b)) => self.block(b, guards),
                    Some(HirElse::ElseIf(inner)) => self.stmt(inner, guards),
                    None => {}
                }
            }
            HirStmtKind::While(w) => {
                self.expr(&mut w.condition, guards);
                // The header condition is re-checked before every iteration, so
                // it dominates the body: extend the guard set with it.
                let body_guards = self.extend(guards, &w.condition);
                self.block(&mut w.body, &body_guards);
            }
            HirStmtKind::ForLoop(fl) => {
                if let Some(init) = &mut fl.init {
                    self.stmt(init, guards);
                }
                if let Some(cond) = &mut fl.condition {
                    self.expr(cond, guards);
                }
                if let Some(upd) = &mut fl.update {
                    self.expr(upd, guards);
                }
                let body_guards = match &fl.condition {
                    Some(cond) => self.extend(guards, cond),
                    None => guards.to_vec(),
                };
                self.block(&mut fl.body, &body_guards);
            }
            HirStmtKind::DoWhile(dw) => {
                // The condition is checked *after* the body — the first
                // iteration is unguarded, so it never extends the guard set.
                self.expr(&mut dw.condition, guards);
                self.block(&mut dw.body, guards);
            }
            HirStmtKind::ForOf(fo) => {
                self.expr(&mut fo.iterable, guards);
                self.block(&mut fo.body, guards);
            }
            HirStmtKind::TryCatch(tc) => {
                self.block(&mut tc.try_block, guards);
                for c in &mut tc.catches {
                    self.block(&mut c.body, guards);
                }
                if let Some(fin) = &mut tc.finally_block {
                    self.block(fin, guards);
                }
            }
            HirStmtKind::TryResources(tr) => self.block(&mut tr.body, guards),
            HirStmtKind::Synchronized(sy) => {
                if let Some(lock) = &mut sy.lock {
                    self.expr(lock, guards);
                }
                self.block(&mut sy.body, guards);
            }
            HirStmtKind::Block(b) => self.block(b, guards),
            HirStmtKind::Defer(inner) => {
                // A `defer`red statement runs at scope exit, reordered past
                // everything after it — no dominating guard holds inside it.
                self.stmt(inner, &[]);
            }
            // Leaves: no sub-block of their own, so the guard set they see is
            // this statement's own and expression descent is uniform.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {
                // Statement-context set retarget: a `recv.set(i, v);` whose
                // result is discarded and whose fault this proof discharges
                // becomes a raw unchecked store. Tried under the *incoming*
                // guards — the set is a (non-pure) call, so the
                // `invalidates_all_guards` zeroing below would otherwise drop
                // its own dominating guard before it could fire.
                if self.retarget_set_stmt(s, guards) {
                    return;
                }
                // A leaf statement that both reads and writes a binding — or
                // that contains a mutating call / field store alongside a
                // candidate access — must not trust a guard on the mutated
                // state for the access in the same statement (evaluation order
                // inside one statement is not tracked, so a mutation anywhere in
                // it conservatively invalidates all guards).
                let live: Vec<LenGuard> = if invalidates_all_guards(s, self.pure, self.table) {
                    Vec::new()
                } else {
                    let killed = assigned_bindings(s);
                    guards
                        .iter()
                        .copied()
                        .filter(|g| !killed.contains(&g.idx) && !killed.contains(&g.recv))
                        .collect()
                };
                let mut w = ExprWalk {
                    lower: self,
                    guards: &live,
                };
                walk_hir_stmt_mut(&mut w, s);
            }
        }
    }

    /// Replace a discarded `recv.set(i, v);` with the raw unchecked store when
    /// the proof discharges its fault. `true` when the statement was rewritten
    /// and needs no further descent.
    fn retarget_set_stmt(&mut self, s: &mut HirStmt, guards: &[LenGuard]) -> bool {
        let HirStmtKind::Expression(e) = &mut s.kind else {
            return false;
        };
        match self.try_retarget_set(e, guards) {
            Some(store) => {
                *e = store;
                true
            }
            None => false,
        }
    }
}
