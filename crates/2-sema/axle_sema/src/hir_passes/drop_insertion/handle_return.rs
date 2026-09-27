//! The `return` exit: the cleanup chain a `return` flushes, and where the
//! returned value is computed relative to it.
//!
//! Split from [`super::handle_stmt`] because it is one question with one
//! wrong answer that costs a use-after-free: the value is evaluated after
//! the chain unless something binds it first. The three cases below name
//! exactly when it must be bound, and what stays alive across the chain.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirStmt, HirStmtKind, NodeBuilder};

use super::collectors::{collect_exit_escaping_locals, collect_locals};
use super::Walker;

impl Walker<'_> {
    /// Flush the cleanup chain at a `return`. The returned value is
    /// evaluated *after* the scope-exit frees, so a binding it reads must
    /// either outlive the frees (it aliases the result) or be hoisted into
    /// a temp computed *before* them. Three cases, freeing as much as is
    /// provably safe.
    ///
    /// The block-tail mirror is `block_tail::hoist_result_past_decs`: same
    /// rules (`is_returnable_pod` ⇒ free every owning binding, since a
    /// scalar copy cannot alias freed storage; else keep the
    /// `collect_exit_escaping_locals` set alive), but applied to the single
    /// block frame rather than the whole scope stack — a `return` flushes
    /// every frame, a fall-through tail flushes only its own.
    pub(super) fn handle_return(
        &mut self,
        expr: Option<HirExpr>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        // A throwing call in the returned expression (`return g();`)
        // unwinds the still-live owned locals.
        if let Some(e) = &expr {
            self.stamp_throwing_calls(e, span);
        }
        match expr {
            // POD value reading through a local while owning bindings are
            // live: a scalar copy can't alias freed storage — hoist it, free
            // EVERY owning binding, return the temp. This fires not only for
            // a direct read of an owning binding (`return c.n;`) but also for
            // a read through a local that may *borrow-alias* one
            // (`let p = b.get(); return p.x;`, where `p` shares `b`'s owned
            // field) — a relation this conservative pass does not track, so
            // hoisting the scalar before the frees is the sound default.
            Some(e)
                if e.ty.is_value_primitive()
                    && self.has_owning_binding_in_scope()
                    && (!collect_locals(&e).is_empty() || self.exit_may_read_adopted()) =>
            {
                let ty = e.ty.clone();
                let (tmp, decl) = self.hoist_into_temp(e, span);
                out.push(decl);
                self.emit_exit_decs(out, &HashSet::new(), span);
                let ret = self.build_expr(span, ty, HirExprKind::Local(tmp));
                out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
            }
            Some(e) => {
                // Locals that may alias the value (everything except a
                // scratch passed borrowed into the returned call, which
                // E0513 forbids the callee from handing back).
                let mut escaping = collect_exit_escaping_locals(&e, self.facts, self.strings);
                // Not a scalar, so the value may carry a pointer read through
                // an adopted `own` parameter — a relation no `LocalId`-keyed
                // test can see. Keep those bindings (see
                // [`Walker::exit_may_read_adopted`]).
                escaping.extend(self.adopted_params.iter().copied());
                // A local in that set may itself only *name* storage another
                // local owns (`let d = h.field(); return d;`) — a relation the
                // declaration carries and this expression cannot show.
                self.borrow_aliases.expand(&mut escaping);
                if self.reads_freeable_owning_binding(&e, &escaping) {
                    // A freeable scratch hides in the value: hoist the value,
                    // free every owning binding except the ones it aliases,
                    // return the temp.
                    let ty = e.ty.clone();
                    let (tmp, decl) = self.hoist_into_temp(e, span);
                    out.push(decl);
                    self.emit_exit_decs(out, &escaping, span);
                    let ret = self.build_expr(span, ty, HirExprKind::Local(tmp));
                    out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
                } else {
                    // Every read may alias the result: skip it and return the
                    // value directly.
                    let mut referenced = collect_locals(&e);
                    referenced.extend(self.adopted_params.iter().copied());
                    self.borrow_aliases.expand(&mut referenced);
                    if self.has_pending_defer() {
                        // Unless a deferred body is owed here. It is user
                        // code that runs as part of this exit, and a value
                        // left in the terminator is evaluated after the whole
                        // chain — so `return x` would report what the
                        // deferred body wrote. Binding it into a temp is what
                        // says "computed first"; the skip set is unchanged,
                        // since what the value may alias is unchanged.
                        let ty = e.ty.clone();
                        let (tmp, decl) = self.hoist_into_temp(e, span);
                        out.push(decl);
                        self.emit_exit_decs(out, &referenced, span);
                        let ret = self.build_expr(span, ty, HirExprKind::Local(tmp));
                        out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
                    } else {
                        self.emit_exit_decs(out, &referenced, span);
                        out.push(HirStmt::new(HirStmtKind::Return(Some(e)), span));
                    }
                }
            }
            None => {
                self.emit_exit_decs(out, &HashSet::new(), span);
                out.push(HirStmt::new(HirStmtKind::Return(None), span));
            }
        }
    }
}
