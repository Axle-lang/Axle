//! Statement routing for the retargeting walk.
//!
//! One arm per `HirStmtKind`: the block-bearing kinds recurse structurally so
//! the guard set entering each sub-block is the one that actually dominates it
//! (a `while` header dominates its body, a `do-while` condition does not, a
//! `defer` body is dominated by nothing); every leaf hands expression descent to
//! `ExprWalk`.
//!
//! Split from `lower` because it is the one place the walk's *shape*
//! decisions live — `Lower`'s other methods carry the guard algebra and
//! the retarget itself.
//!
//! **Re-entry.** A loop body runs again after a later statement of the previous
//! iteration, and a `catch` / `finally` runs after any prefix of the protected
//! block. A guard from before such a statement therefore reaches its parts only
//! after the statement *as a whole* has been asked what it may invalidate
//! (`Lower::retain_surviving`); the header condition then re-establishes the
//! guard it re-checks.

use axle_hir::stmt::{HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::walk_hir_stmt_mut;

use super::lower::{ExprWalk, LenGuard, Lower};

impl Lower<'_> {
    /// Route each statement under the guards that dominate it.
    ///
    /// Exhaustive: this rewrite turns a null-returning call into a raw unchecked
    /// access, so a statement kind that reaches the leaf arm without its own
    /// sub-blocks having been given the right guard set would retarget under a
    /// guard that does not hold there. A new `HirStmtKind` must be placed here
    /// explicitly rather than inherit the leaf treatment.
    pub(super) fn stmt(&mut self, s: &mut HirStmt, guards: &[LenGuard]) {
        let carried = self.carried_guards(s, guards);
        match &mut s.kind {
            HirStmtKind::If(iff) => {
                // The condition's own effects run before either arm, so reduce the
                // base by them before adding the guard the condition establishes.
                // The two arms are alternatives, not a sequence: the base is this
                // statement's condition alone, never the whole `if` (which is why
                // `carried_guards` excludes it — nothing re-enters).
                let mut base = guards.to_vec();
                self.retain_surviving_expr(&mut base, &iff.condition);
                self.expr(&mut iff.condition, &base);
                let then_guards = self.extend(&base, &iff.condition);
                self.statement_block(&mut iff.then_block, &then_guards);
                match &mut iff.else_arm {
                    Some(HirElse::Block(b)) => self.statement_block(b, &base),
                    Some(HirElse::ElseIf(inner)) => self.stmt(inner, &base),
                    None => {}
                }
            }
            HirStmtKind::While(w) => {
                self.expr(&mut w.condition, &carried);
                // The header condition is re-checked before every iteration, so
                // it dominates the body: extend the guard set with it.
                let body_guards = self.extend(&carried, &w.condition);
                self.statement_block(&mut w.body, &body_guards);
            }
            HirStmtKind::ForLoop(fl) => {
                // `init` runs once, before the back edge exists.
                if let Some(init) = &mut fl.init {
                    self.stmt(init, guards);
                }
                if let Some(cond) = &mut fl.condition {
                    self.expr(cond, &carried);
                }
                if let Some(upd) = &mut fl.update {
                    self.expr(upd, &carried);
                }
                let body_guards = match &fl.condition {
                    Some(cond) => self.extend(&carried, cond),
                    None => carried.clone(),
                };
                self.statement_block(&mut fl.body, &body_guards);
            }
            HirStmtKind::DoWhile(dw) => {
                // The condition is checked *after* the body — the first
                // iteration is unguarded, so it never extends the guard set.
                self.expr(&mut dw.condition, &carried);
                self.statement_block(&mut dw.body, &carried);
            }
            HirStmtKind::ForOf(fo) => {
                // The iterable is evaluated once, before the body: reduce the
                // guards by its own effects as for an `if` header, while the body
                // (which re-enters through the iterator protocol) takes the
                // whole-statement kill `carried` already holds.
                let mut base = guards.to_vec();
                self.retain_surviving_expr(&mut base, &fo.iterable);
                self.expr(&mut fo.iterable, &base);
                self.statement_block(&mut fo.body, &carried);
            }
            HirStmtKind::TryCatch(tc) => {
                // The protected block starts under the entry guards; a handler
                // or `finally` starts after an arbitrary prefix of it.
                self.statement_block(&mut tc.try_block, guards);
                for c in &mut tc.catches {
                    self.statement_block(&mut c.body, &carried);
                }
                if let Some(fin) = &mut tc.finally_block {
                    self.statement_block(fin, &carried);
                }
            }
            HirStmtKind::Synchronized(sy) => {
                // The lock expression runs before the body is entered: reduce the
                // guards by its effects before handing them to the body.
                let mut base = guards.to_vec();
                self.retain_surviving_expr(&mut base, &sy.lock);
                self.expr(&mut sy.lock, &base);
                self.statement_block(&mut sy.body, &base);
            }
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => self.statement_block(b, guards),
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
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {
                // Statement-context set retarget: a discarded `recv.set(i, v)` whose
                // fault this proof discharges becomes a raw unchecked store. Tried
                // under the *incoming* guards — the set call is a non-pure call whose
                // own dominating guard the zeroing below would otherwise drop first —
                // but the retarget reduces those guards by the call's argument effects
                // (`try_retarget_set`), since an argument mutating before the store
                // would invalidate the very bound the guard states.
                if self.retarget_set_stmt(s, guards) {
                    return;
                }
                // A leaf that both reads and writes a binding, or holds a mutating
                // call / field store beside a candidate access, must not trust a guard
                // on the mutated state (evaluation order inside one statement is not
                // tracked, so a mutation anywhere conservatively invalidates all).
                let mut live = guards.to_vec();
                self.retain_surviving(&mut live, s);
                let mut w = ExprWalk {
                    lower: self,
                    guards: &live,
                };
                walk_hir_stmt_mut(&mut w, s);
            }
        }
    }

    /// The guards that still hold at a re-entry point of `s`: a loop's condition,
    /// update and body (entered again from the back edge) and a `try`'s handlers
    /// (entered after a prefix of the protected block). Empty for any other
    /// statement, whose parts run once, in order, and are covered by the
    /// sequential kill in [`Lower::block`].
    ///
    /// Adding a re-entering statement kind means adding it here; the routing
    /// match stays exhaustive, so the arm that reads `carried` cannot be missed.
    fn carried_guards(&self, s: &HirStmt, guards: &[LenGuard]) -> Vec<LenGuard> {
        if !matches!(
            s.kind,
            HirStmtKind::While(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForOf(_)
                | HirStmtKind::TryCatch(_)
        ) {
            return Vec::new();
        }
        let mut carried = guards.to_vec();
        self.retain_surviving(&mut carried, s);
        carried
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
