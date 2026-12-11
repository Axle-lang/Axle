//! The walk's aliasing rules: a tracked binding written a fresh value, or a
//! copy of another.
//!
//! A copy (`let h = g;`, `h = g`) names the same one-shot handle; it does not
//! read the handle away. The read of the source that the copy performs
//! therefore settles a release reservation the copy is transferring, not
//! consuming. A **declaration** copy re-arms it under the handle's owner
//! (`Flow::revive_release`): the target is born inside the source's scope, so a
//! cancel at the source's exit cannot find a surviving name. An **assignment**
//! copy drops the reservation instead, because the two names' lifetimes are not
//! ordered here. A reading through any name still settles the whole set
//! (`Flow::settle`), which is what keeps a copy from being cancelled twice.
//!
//! Entry: the current path's `Flow` and the binding written. Exit: the state
//! where the binding names its new value and every reservation follows an owner
//! that still holds it.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::DoubleConsume;
use crate::hir_analyses::shared::handle_flow::flow::Binding;

impl DoubleConsume<'_> {
    /// Walk a declaration: `init` is what the new binding names. A declaration
    /// whose initialiser is a bare tracked binding copies that handle, so its
    /// release stays owed under the source's owner.
    ///
    /// A declaration is the one copy that may re-arm it: the target is born
    /// inside the source's scope, so it dies no later than the source and a
    /// cancel at the source's exit cannot find a surviving name.
    pub(super) fn walk_declaration(&mut self, local: LocalId, init: Option<&HirExpr>) {
        let copied = if self.handles.tracks(Binding::Local(local)) {
            self.owed_copy_source(init)
        } else {
            None
        };
        // A `VariableDecl`'s generic walk reads its initialiser and nothing
        // else.
        if let Some(value) = init {
            self.visit_expr(value);
        }
        self.rebind(Binding::Local(local), init);
        self.revive_copy(copied);
    }

    /// Walk a write to a local or parameter. An assignment from another
    /// binding's handle is a copy, but it re-arms nothing: the target was
    /// declared earlier than this statement, so which of the two names outlives
    /// the other is not known here. A reservation left on the source could be
    /// cancelled at a block exit the target survives, freeing a row it still
    /// holds; dropping it leaks the handle instead, never releases it twice.
    pub(super) fn walk_assignment(&mut self, expr: &HirExpr, write: &HirAssignExpr) {
        walk_hir_expr(self, expr);
        self.assign(&write.target, &write.value);
    }

    /// `b` is written `value`: a copy of another binding's handle, a launch, or
    /// a value that names no handle.
    pub(super) fn rebind(&mut self, b: Binding, value: Option<&HirExpr>) {
        if !self.handles.tracks(b) {
            return;
        }
        self.rebound.insert(b);
        let copy_of = value.and_then(|v| self.handles.binding(v));
        let minted = copy_of.is_none()
            && value.is_some_and(|v| self.marks_launch.is_some_and(|marks| marks(v)));
        if let Some(flow) = self.state.as_mut() {
            flow.rebind(b, copy_of);
            if minted {
                flow.mint(b);
            } else if copy_of.is_none() {
                // The new value is not a handle name, so `b` stops naming one:
                // its reading is over under both polarities.
                flow.settle(b);
            }
        }
    }

    /// A write of another **local** or **parameter** — a store into a field,
    /// element or pointee is a hand-over the store scan clears instead.
    fn assign(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(id) => self.rebind(Binding::Local(*id), Some(value)),
            HirLValue::Param(id) => self.rebind(Binding::Param(*id), Some(value)),
            HirLValue::Index { receiver, idx, .. } => {
                let Some(b) = self.handles.binding(receiver) else {
                    return;
                };
                let at = if let HirExprKind::IntLiteral(i) = idx.kind {
                    Some(i)
                } else {
                    None
                };
                if let Some(flow) = self.state.as_mut() {
                    flow.refill(b, at);
                }
            }
            HirLValue::Field { .. } | HirLValue::Deref(_) | HirLValue::Error => {}
        }
    }

    /// The tracked binding `value` copies without consuming, when its release
    /// is still owed here: `let h = g;` hands the handle to `h`.
    ///
    /// Captured before the copy is walked, because that walk reads the source
    /// and settles it; [`Self::revive_copy`] re-arms it. A source already read
    /// earlier is not owed and is left settled.
    fn owed_copy_source(&self, value: Option<&HirExpr>) -> Option<Binding> {
        let source = value.and_then(|v| self.handles.binding(v))?;
        self.state
            .as_ref()
            .filter(|flow| flow.owes_release(source))
            .map(|_| source)
    }

    /// Re-arm the reservation the copy's source read settled, under the
    /// handle's owner.
    fn revive_copy(&mut self, source: Option<Binding>) {
        if let Some(source) = source {
            if let Some(flow) = self.state.as_mut() {
                flow.revive_release(source);
            }
        }
    }
}
