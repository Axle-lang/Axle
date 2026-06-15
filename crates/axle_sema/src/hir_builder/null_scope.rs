//! Smart-narrowing for `Nullable<T>` bindings.
//!
//! Tracks which `Local` / `Param` bindings are statically proven
//! non-null in the current lexical frame. The walker pushes a frame
//! on every `if` / `while` / `match`-arm body entry and pops it on
//! exit, so a narrowing established by a then-branch never leaks
//! into siblings or the enclosing scope.
//!
//! The narrowing is consumed by `expr::access::field_access` to
//! decide whether to peel a `Nullable<T>` receiver: if the receiver
//! is a tracked binding proven non-null, the field lookup runs
//! against the inner type; otherwise sema rejects the access with
//! [`crate::error::SemanticError::field_on_nullable_receiver`] and
//! suggests `?.` or a `if (x != null) { … }` narrowing.
//!
//! Symmetric in spirit to [`crate::hir_builder::bounds::BoundsScope`]
//! — same frame stack discipline, different payload (a flat set of
//! "known non-null" keys instead of per-id `IntRange` entries).

use axle_hir::{LocalId, ParamId};
use std::collections::HashSet;

/// Stable identity for a binding the narrowing can mention. Locals
/// and params are the only shapes today; field reads / call results
/// have no stable identity across two reads, so we deliberately
/// don't track them — narrowing on `obj.f != null` would need a
/// purity proof on `f` to be sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NullKey {
    Local(LocalId),
    Param(ParamId),
}

/// Per-binding "proven non-null" set, stacked like
/// [`crate::hir_builder::bounds::BoundsScope`]. A binding mentioned
/// in any frame on the stack is considered non-null in the current
/// expression position.
#[derive(Debug, Default)]
pub(crate) struct NullScope {
    frames: Vec<HashSet<NullKey>>,
}

impl NullScope {
    pub(crate) fn new() -> Self {
        Self {
            frames: vec![HashSet::new()],
        }
    }

    pub(crate) fn push(&mut self) {
        self.frames.push(HashSet::new());
    }

    pub(crate) fn pop(&mut self) {
        // Keep the root frame so a stray pop doesn't desync the
        // stack — mirrors `BoundsScope::pop`.
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Mark `key` as proven non-null in the top frame.
    pub(crate) fn mark_non_null(&mut self, key: NullKey) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(key);
        }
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
        for frame in &mut self.frames {
            frame.remove(&key);
        }
    }

    /// `true` if any frame on the stack proves `key` non-null.
    pub(crate) fn is_non_null(&self, key: NullKey) -> bool {
        self.frames.iter().any(|f| f.contains(&key))
    }

    /// Number of frames currently on the stack — for tests that
    /// want to assert push / pop symmetry.
    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.frames.len()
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
        // `x.field` is no longer treated as non-null.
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
