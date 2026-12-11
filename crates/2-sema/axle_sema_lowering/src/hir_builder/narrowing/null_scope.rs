//! Smart-narrowing for `Nullable<T>` bindings.
//!
//! Tracks which `Local` / `Param` bindings are statically proven
//! non-null in the current lexical frame. The walker pushes a frame
//! on every `if` / `while` / `match`-arm body entry and pops it on
//! exit, so a narrowing established by a then-branch never leaks
//! into siblings or the enclosing scope.
//!
//! The narrowing is consumed by the two member-access paths — field
//! reads (`expr::access_grp::access::field_access`) and method calls
//! (`expr::dispatch::calls::method::method_call`) — through the one
//! predicate [`receiver_is_proven_non_null`]. If the receiver is a
//! tracked binding proven non-null, the lookup runs against the inner
//! type; otherwise sema rejects the access with
//! [`field_on_nullable_receiver`](crate::error::SemanticError::field_on_nullable_receiver)
//! or [`method_on_nullable_receiver`](crate::error::SemanticError::method_on_nullable_receiver)
//! and suggests `?.` or an `if (x != null) { … }` narrowing.
//!
//! One predicate rather than one per access form, because the two
//! answers cannot differ: dereferencing a null receiver to read a
//! field and dereferencing it to load a dispatch tag fault the same
//! way, and a path that answered "proven" where the other answered
//! "not" would accept a program the other rejects.
//!
//! Symmetric in spirit to [`crate::hir_builder::bounds::BoundsScope`]
//! — same frame stack discipline, different payload (a flat set of
//! "known non-null" keys instead of per-id `IntRange` entries).

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::scope::ScopeStack;

use crate::hir_builder::ctx::LowerCtx;

/// `true` when `receiver` is a binding the current narrowing frame has
/// proven non-null.
///
/// Only a `Local` / `Param` can be proven: those are the shapes
/// [`NullKey`] gives a stable identity, and a field read or a call result
/// has none across two reads. Anything else answers `false`, which is the
/// safe direction — it declines the access and points the user at `?.` or
/// an explicit narrowing, where the alternative is a load that faults.
pub(crate) fn receiver_is_proven_non_null(receiver: &HirExpr, ctx: &LowerCtx) -> bool {
    let key = match &receiver.kind {
        HirExprKind::Local(id) => NullKey::Local(*id),
        HirExprKind::Param(id) => NullKey::Param(*id),
        _ => return false,
    };
    ctx.fn_ctx.null_scope.is_non_null(key)
}

/// Stable identity for a binding the narrowing can mention. Locals
/// and params are the only shapes; field reads / call results
/// have no stable identity across two reads, so we deliberately
/// don't track them — narrowing on `obj.f != null` would need a
/// purity proof on `f` to be sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NullKey {
    Local(LocalId),
    Param(ParamId),
}

/// Per-binding "proven non-null" set over a [`ScopeStack`] — the generic
/// frame-stack mechanism lives in the kernel; this type is the set-shaped
/// consumer (payload `()`, so a binding present in any frame is proven
/// non-null in the current expression position).
#[derive(Debug, Default)]
pub(crate) struct NullScope {
    scope: ScopeStack<NullKey, ()>,
}

impl NullScope {
    pub(crate) fn new() -> Self {
        Self {
            scope: ScopeStack::new(),
        }
    }

    pub(crate) fn push(&mut self) {
        self.scope.push();
    }

    pub(crate) fn pop(&mut self) {
        self.scope.pop();
    }

    /// Mark `key` as proven non-null in the top frame.
    pub(crate) fn mark_non_null(&mut self, key: NullKey) {
        self.scope.insert(key, ());
    }

    /// Drop any "proven non-null" narrowing for `key` across **every**
    /// frame on the stack. Called when the binding is reassigned to a
    /// possibly-null value: the prior `x != null` proof ceases to
    /// describe the live value, so leaving the narrowing in place would
    /// accept `x.field` on a statically-null value with no diagnostic.
    /// Clearing every frame (not just the top) is required for soundness
    /// when the reassignment sits in a block nested below the frame that
    /// established the proof, e.g. `if (x != null) { if (c) { x = null; }
    /// x.field }` — the proof lives in the `if`-body frame, the
    /// reassignment in the inner one.
    pub(crate) fn clear_non_null(&mut self, key: NullKey) {
        self.scope.remove_all(&key);
    }

    /// `true` if any frame on the stack proves `key` non-null.
    pub(crate) fn is_non_null(&self, key: NullKey) -> bool {
        self.scope.contains(&key)
    }

    /// Number of frames currently on the stack — for tests that
    /// want to assert push / pop symmetry.
    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.scope.depth()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_scope_proves_nothing() {
        let s = NullScope::new();
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn marked_in_top_frame_is_visible() {
        let mut s = NullScope::new();
        s.mark_non_null(NullKey::Local(LocalId::new(7)));
        assert!(s.is_non_null(NullKey::Local(LocalId::new(7))));
    }

    #[test]
    fn pop_drops_inner_frame_marks() {
        let mut s = NullScope::new();
        s.push();
        s.mark_non_null(NullKey::Local(LocalId::new(3)));
        assert!(s.is_non_null(NullKey::Local(LocalId::new(3))));
        s.pop();
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(3))));
    }

    #[test]
    fn outer_frame_marks_visible_inside_pushed_frame() {
        let mut s = NullScope::new();
        s.mark_non_null(NullKey::Param(ParamId::new(1)));
        s.push();
        assert!(s.is_non_null(NullKey::Param(ParamId::new(1))));
        s.pop();
    }

    #[test]
    fn clear_non_null_reassign_drops_top_frame_narrowing() {
        // Models `if (x != null) { x = null; }`: the narrowing proven
        // by the condition must be dropped when `x` is reassigned, so a
        // later `x.field` reads as a full `T?` again, not non-null.
        let mut s = NullScope::new();
        s.push();
        s.mark_non_null(NullKey::Local(LocalId::new(5)));
        assert!(s.is_non_null(NullKey::Local(LocalId::new(5))));
        s.clear_non_null(NullKey::Local(LocalId::new(5)));
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(5))));
    }

    #[test]
    fn clear_non_null_reassign_in_nested_frame_drops_outer_narrowing() {
        // Models `if (x != null) { if (c) { x = null; } x.field }`: the
        // proof lives in the outer (`if`-body) frame, the reassignment in
        // the inner one. Clearing must reach the outer frame so the later
        // `x.field` is not treated as non-null.
        let mut s = NullScope::new();
        s.push();
        s.mark_non_null(NullKey::Local(LocalId::new(5)));
        s.push();
        s.clear_non_null(NullKey::Local(LocalId::new(5)));
        s.pop();
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(5))));
    }

    #[test]
    fn clear_non_null_untracked_key_is_noop() {
        let mut s = NullScope::new();
        s.clear_non_null(NullKey::Param(ParamId::new(9)));
        assert!(!s.is_non_null(NullKey::Param(ParamId::new(9))));
    }

    #[test]
    fn pop_keeps_root_frame() {
        let mut s = NullScope::new();
        // Root + zero pushes: frame_count == 1. Popping must not
        // desync past the root.
        assert_eq!(s.frame_count(), 1);
        s.pop();
        assert_eq!(s.frame_count(), 1);
    }
}
