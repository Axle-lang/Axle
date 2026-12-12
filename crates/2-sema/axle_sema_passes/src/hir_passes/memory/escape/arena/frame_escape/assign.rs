//! Where a store ties its value: to the container it lands in, or to the frame.

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use super::route::EscapeRoute;
use super::walker::FrameWalker;

impl FrameWalker<'_> {
    /// Classify `target = value` (or a compound update of `target`).
    pub(super) fn handle_assign(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            // No real slot to track.
            HirLValue::Error => {}
            // `local_origins` records `VariableDecl` inits only, so a
            // reassignment (`q = p`) is invisible to it; the shared seal needs it
            // to escape a laundered value that outlives the frame.
            HirLValue::Local(id) => self.record_local_reassign(*id, value),
            // Param storage outlives the frame; a Deref might point at a global
            // or heap region the caller can read.
            HirLValue::Param(_) | HirLValue::Deref(_) => {
                self.mark_frame(value, EscapeRoute::StoredOutsideTheFrame)
            }
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                self.store_into_projection(receiver, value);
            }
        }
    }

    /// A store through `receiver.field` / `receiver[i]`.
    ///
    /// A receiver local with a known origin ties the write to that alloc's
    /// escape status, except for a `HeapOwned<class>` value: the container's
    /// destructor `libc::free`s it, so it frame-escapes. A container the arena
    /// plan admitted is the exception to the exception — it registers no
    /// destructor, so the child is held by it and goes with it. Any other
    /// receiver — a parameter alias, an untracked re-bind, a `Deref` — cannot
    /// prove itself frame-local, so the value frame-escapes: an
    /// `arr[i] = new T()` must never silently promote a still-reachable
    /// allocation.
    ///
    /// An indexed store owes no owned-field guard lift beyond this: an element is
    /// reclaimed by the container's element teardown, not the single-assignment
    /// shape the arena promotion tracks.
    fn store_into_projection(&mut self, receiver: &HirExpr, value: &HirExpr) {
        let HirExprKind::Local(id) = &receiver.kind else {
            return self.mark_frame(value, EscapeRoute::StoredIntoAnUnprovenPlace);
        };
        if !self.local_origins.contains_local(*id) {
            return self.mark_frame(value, EscapeRoute::StoredIntoAnUnprovenPlace);
        }
        if value.ty.is_heap_owned_object() && !self.child_hosts.contains(id) {
            return self.mark_frame(value, EscapeRoute::FreedByItsContainer);
        }
        self.add_local_dep(*id, value);
    }
}
