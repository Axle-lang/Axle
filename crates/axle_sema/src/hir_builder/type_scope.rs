//! Smart-cast narrowing for class bindings proven by `is`.
//!
//! Tracks which `Local` / `Param` bindings the flow has proven to be a
//! specific subclass in the current lexical frame. The walker pushes a
//! frame on every `if` / `while` / block-scope entry and pops it on
//! exit, so a narrowing established by a then-branch never leaks into
//! siblings or the enclosing scope.
//!
//! The narrowing is consumed by
//! [`crate::hir_builder::expr::leaves::identifier`]: a read of a tracked
//! binding carries the narrowed type instead of its declared type, so
//! `if (b is Dirt) { b.surface() }` resolves the method against `Dirt`
//! and a proven `b as Dirt` collapses to an identity reinterpret. Only
//! reads narrow — the lvalue (write) path keeps the declared type, and a
//! reassignment clears the proof (see
//! [`crate::hir_builder::expr::assignment`]).
//!
//! Symmetric in spirit to [`crate::hir_builder::null_scope::NullScope`]
//! — same frame-stack discipline, different payload (the proven
//! subclass type instead of a "known non-null" flag).

use axle_hir::{HirType, LocalId, ParamId};
use std::collections::HashMap;

/// Stable identity for a binding the narrowing can mention. Locals and
/// params are the only shapes today; field reads / call results have no
/// stable identity across two reads, so a narrowing on `obj.f is T`
/// would need a purity proof on `f` to be sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TypeKey {
    Local(LocalId),
    Param(ParamId),
}

/// Per-binding "proven subclass" table, stacked like
/// [`crate::hir_builder::null_scope::NullScope`]. The payload is the
/// narrowed type (the binding's declared wrapper rebuilt around the
/// proven subclass id). Inner frames shadow outer ones so a nested
/// `if (b is Animal) { if (b is Dog) … }` reads `b` as the most
/// specific proof in scope.
#[derive(Debug, Default)]
pub(crate) struct TypeScope {
    frames: Vec<HashMap<TypeKey, HirType>>,
}

impl TypeScope {
    pub(crate) fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    pub(crate) fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    pub(crate) fn pop(&mut self) {
        // Keep the root frame so a stray pop doesn't desync the stack —
        // mirrors `NullScope::pop`.
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Record that `key` is proven to have narrowed type `ty` in the top
    /// frame.
    pub(crate) fn mark(&mut self, key: TypeKey, ty: HirType) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(key, ty);
        }
    }

    /// The narrowed type proven for `key`, searching inner frames first
    /// so the most specific proof in scope wins. `None` when no frame
    /// narrows it.
    pub(crate) fn narrowed(&self, key: TypeKey) -> Option<HirType> {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| frame.get(&key))
            .cloned()
    }

    /// Drop any narrowing for `key` across **every** frame on the stack.
    /// Called when the binding is reassigned: the prior `is` proof no
    /// longer describes the live value, so leaving it in place would let
    /// a member access resolve against a subclass the new value may not
    /// be. Clearing every frame (not just the top) is required when the
    /// reassignment sits in a block nested below the frame that
    /// established the proof — the same soundness reason as
    /// [`crate::hir_builder::null_scope::NullScope::clear_non_null`].
    pub(crate) fn clear(&mut self, key: TypeKey) {
        for frame in &mut self.frames {
            frame.remove(&key);
        }
    }

    /// Number of frames currently on the stack — for tests that assert
    /// push / pop symmetry.
    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.frames.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::TypeId;

    fn user(id: u32) -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(id))))
    }

    #[test]
    fn root_scope_narrows_nothing() {
        let s = TypeScope::new();
        assert!(s.narrowed(TypeKey::Local(LocalId::new(0))).is_none());
    }

    #[test]
    fn marked_in_top_frame_is_visible() {
        let mut s = TypeScope::new();
        s.mark(TypeKey::Local(LocalId::new(7)), user(3));
        assert_eq!(s.narrowed(TypeKey::Local(LocalId::new(7))), Some(user(3)));
    }

    #[test]
    fn pop_drops_inner_frame_marks() {
        let mut s = TypeScope::new();
        s.push();
        s.mark(TypeKey::Local(LocalId::new(3)), user(5));
        assert!(s.narrowed(TypeKey::Local(LocalId::new(3))).is_some());
        s.pop();
        assert!(s.narrowed(TypeKey::Local(LocalId::new(3))).is_none());
    }

    #[test]
    fn inner_frame_shadows_outer_with_more_specific_proof() {
        // `if (b is Animal) { if (b is Dog) … }` — the inner Dog proof
        // wins over the outer Animal one.
        let mut s = TypeScope::new();
        s.mark(TypeKey::Param(ParamId::new(1)), user(2)); // Animal
        s.push();
        s.mark(TypeKey::Param(ParamId::new(1)), user(9)); // Dog
        assert_eq!(s.narrowed(TypeKey::Param(ParamId::new(1))), Some(user(9)));
        s.pop();
        // Back to the outer Animal proof once the inner frame pops.
        assert_eq!(s.narrowed(TypeKey::Param(ParamId::new(1))), Some(user(2)));
    }

    #[test]
    fn clear_reassign_drops_narrowing_across_frames() {
        // Models `if (b is Dirt) { if (c) { b = otherBiome; } b.surface() }`:
        // the proof lives in the outer frame, the reassignment in the
        // inner one. Clearing must reach the outer frame.
        let mut s = TypeScope::new();
        s.push();
        s.mark(TypeKey::Local(LocalId::new(5)), user(4));
        s.push();
        s.clear(TypeKey::Local(LocalId::new(5)));
        s.pop();
        assert!(s.narrowed(TypeKey::Local(LocalId::new(5))).is_none());
    }

    #[test]
    fn pop_keeps_root_frame() {
        let mut s = TypeScope::new();
        assert_eq!(s.frame_count(), 1);
        s.pop();
        assert_eq!(s.frame_count(), 1);
    }
}
