//! Lexically-scoped, shadowing key→value stack — the frame-stack
//! mechanism a flow-sensitive walker repeats for every kind of scoped
//! fact (type narrowings, null-ness proofs, value ranges, …).
//!
//! A [`ScopeStack`] is a non-empty stack of frames, each a `key → value`
//! map. The bottom frame is the permanent *root*; `push` enters a nested
//! lexical scope and `pop` leaves it (never removing the root, so a stray
//! pop can't desync the stack). A lookup searches inner frames first, so
//! an inner binding **shadows** an outer one — the discipline every
//! `if` / loop / block scope needs to keep a fact proven in a branch from
//! leaking to its siblings or its parent.
//!
//! It names no Axle type: the key and value are the caller's own
//! (`K: Eq + Hash`, any `V`), so it stays L0 (R-09). The consumer wraps it
//! in a domain type that renames the operations to its vocabulary
//! (`mark` / `narrowed` / `is_non_null` / …); the mechanism — the frame
//! stack, the shadowing search, the clear-across-all-frames on
//! invalidation — lives here once.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

/// A non-empty stack of `K → V` frames with shadowing lookup. The root
/// frame is always present; `push`/`pop` bracket a nested scope.
#[derive(Debug, Clone)]
pub struct ScopeStack<K, V> {
    frames: Vec<HashMap<K, V>>,
}

impl<K: Eq + Hash, V> Default for ScopeStack<K, V> {
    /// A fresh stack holding only the root frame — same as [`Self::new`],
    /// so `default()` can never hand back an empty (root-less) stack whose
    /// `insert` would silently no-op.
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash, V> ScopeStack<K, V> {
    /// A stack with a single empty root frame.
    pub fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    /// Enter a nested scope — subsequent [`Self::insert`]s land in this
    /// frame and vanish on the matching [`Self::pop`].
    pub fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    /// Leave the innermost scope. The root frame is never popped, so an
    /// unbalanced `pop` leaves the stack at the root rather than empty.
    pub fn pop(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Bind `key → value` in the innermost frame, shadowing any binding
    /// of `key` in an outer frame until this frame is popped.
    pub fn insert(&mut self, key: K, value: V) {
        // `frames` is non-empty by construction, so `last_mut` is `Some`.
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(key, value);
        }
    }

    /// The value bound to `key`, searching innermost → outermost so the
    /// most local binding wins. `None` if no frame binds it. Borrow-generic
    /// so an owned-key stack (`K = String`) resolves from a borrowed probe
    /// (`&str`) without allocating — the shape name resolution needs on its
    /// hot path.
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.frames.iter().rev().find_map(|frame| frame.get(key))
    }

    /// Mutable reference to `key`'s binding, searching innermost →
    /// outermost (the same shadowing order as [`Self::get`]). `None` if
    /// no frame binds it. Lets a consumer tighten a binding in place (a
    /// range narrowing) without disturbing the frame it lives in.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.frames
            .iter_mut()
            .rev()
            .find_map(|frame| frame.get_mut(key))
    }

    /// `true` iff any frame binds `key` (presence-only lookup, for a
    /// set-shaped consumer carrying `V = ()`).
    pub fn contains(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    /// Drop `key`'s binding from **every** frame, not just the innermost.
    /// The invalidation shape a consumer needs when a proof stops holding
    /// (a reassignment): the binding that established the fact may sit in
    /// an outer frame while the invalidating write sits in an inner one,
    /// so clearing only the top frame would leave a stale outer proof.
    pub fn remove_all(&mut self, key: &K) {
        for frame in &mut self.frames {
            frame.remove(key);
        }
    }

    /// Number of frames on the stack (root = 1). For push/pop-symmetry
    /// assertions in consumer tests.
    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    /// Drop, across **every** frame, each binding whose `(key, value)`
    /// fails the predicate. The value-directed invalidation a consumer
    /// needs when a fact keyed by one entity is invalidated by a change
    /// to a *different* entity it references — e.g. a range keyed by an
    /// index variable but proven against an array whose binding was just
    /// reassigned. `remove_all` clears by key; this clears by predicate.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        for frame in &mut self.frames {
            frame.retain(|k, v| keep(k, v));
        }
    }

    /// `true` iff the innermost (top) frame binds `key`. Unlike
    /// [`Self::contains`], which searches every frame, this asks the top
    /// frame alone — the shape a consumer needs to reject a re-binding in
    /// the current scope while still letting an inner scope shadow an outer
    /// one. Borrow-generic for the same alloc-free-probe reason as
    /// [`Self::get`].
    pub fn top_contains<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.frames
            .last()
            .map(|frame| frame.contains_key(key))
            .unwrap_or(false)
    }

    /// Iterate every `(key, value)` binding, innermost frame first, so a
    /// shadowing binding is yielded before the one it shadows, and in ascending
    /// key order within a frame. The shape a consumer needs to reverse-index by
    /// value — recovering a key from a payload it carries — stopping at the
    /// first match: the order is fixed, so two payloads that compare equal
    /// always recover the same key.
    ///
    /// Each frame is sorted as it is reached, so a full walk costs
    /// `O(n log n)` per frame.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)>
    where
        K: Ord,
    {
        self.frames.iter().rev().flat_map(|frame| {
            let mut bindings: Vec<(&K, &V)> = frame.iter().collect();
            bindings.sort_by(|left, right| left.0.cmp(right.0));
            bindings
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_holds_one_root_frame() {
        let s: ScopeStack<u32, ()> = ScopeStack::new();
        assert_eq!(s.depth(), 1);
    }

    #[test]
    fn default_matches_new_with_root() {
        let s: ScopeStack<u32, i32> = ScopeStack::default();
        assert_eq!(s.depth(), 1);
    }

    #[test]
    fn insert_in_top_frame_is_visible() {
        let mut s = ScopeStack::new();
        s.insert(7u32, "x");
        assert_eq!(s.get(&7), Some(&"x"));
        assert!(s.contains(&7));
    }

    #[test]
    fn pop_drops_inner_frame_bindings() {
        let mut s = ScopeStack::new();
        s.push();
        s.insert(3u32, 9i32);
        assert_eq!(s.get(&3), Some(&9));
        s.pop();
        assert_eq!(s.get(&3), None);
    }

    #[test]
    fn inner_frame_shadows_outer() {
        let mut s = ScopeStack::new();
        s.insert(1u32, "animal");
        s.push();
        s.insert(1u32, "dog");
        assert_eq!(s.get(&1), Some(&"dog"));
        s.pop();
        assert_eq!(s.get(&1), Some(&"animal"));
    }

    #[test]
    fn outer_binding_visible_inside_pushed_frame() {
        let mut s = ScopeStack::new();
        s.insert(1u32, ());
        s.push();
        assert!(s.contains(&1));
    }

    #[test]
    fn remove_all_clears_an_outer_binding_from_an_inner_frame() {
        // Proof in the outer frame, invalidation in the inner one — the
        // clear must reach the outer frame.
        let mut s = ScopeStack::new();
        s.push();
        s.insert(5u32, "t");
        s.push();
        s.remove_all(&5);
        s.pop();
        assert_eq!(s.get(&5), None);
    }

    #[test]
    fn pop_never_removes_the_root() {
        let mut s: ScopeStack<u32, ()> = ScopeStack::new();
        assert_eq!(s.depth(), 1);
        s.pop();
        assert_eq!(s.depth(), 1);
    }

    #[test]
    fn remove_all_of_absent_key_is_noop() {
        let mut s: ScopeStack<u32, ()> = ScopeStack::new();
        s.remove_all(&9);
        assert!(!s.contains(&9));
    }

    #[test]
    fn get_mut_tightens_the_innermost_binding_in_place() {
        let mut s = ScopeStack::new();
        s.insert(1u32, 10i64);
        s.push();
        s.insert(1u32, 20i64);
        *s.get_mut(&1).expect("bound in inner frame") = 15;
        assert_eq!(s.get(&1), Some(&15));
        s.pop();
        // The outer binding is untouched by the inner tighten.
        assert_eq!(s.get(&1), Some(&10));
    }

    #[test]
    fn get_mut_of_absent_key_is_none() {
        let mut s: ScopeStack<u32, i64> = ScopeStack::new();
        assert!(s.get_mut(&9).is_none());
    }

    #[test]
    fn top_contains_ignores_outer_frame() {
        let mut s = ScopeStack::new();
        s.insert(1u32, "outer");
        s.push();
        // Bound in the outer frame, not the top one.
        assert!(!s.top_contains(&1));
        assert!(s.contains(&1));
        s.insert(2u32, "inner");
        assert!(s.top_contains(&2));
    }

    #[test]
    fn iter_yields_inner_before_outer() {
        let mut s = ScopeStack::new();
        s.insert(1u32, "animal");
        s.push();
        s.insert(1u32, "dog");
        // The shadowing (inner) binding must be visited before the shadowed
        // one, so a first-match reverse lookup finds the live binding.
        let first = s.iter().find(|(k, _)| **k == 1).map(|(_, v)| *v);
        assert_eq!(first, Some("dog"));
    }

    /// Two stacks given the same bindings in opposite orders walk identically,
    /// ascending by key within a frame. Reddens on a hash-order walk: each
    /// `HashMap` seeds its own hasher, so the two orders would differ.
    #[test]
    fn test_iter_walks_a_frame_in_key_order_whatever_the_insertion_order() {
        const BINDINGS: u32 = 64;
        let mut ascending = ScopeStack::new();
        let mut descending = ScopeStack::new();
        for key in 0..BINDINGS {
            ascending.insert(key, key);
            descending.insert(BINDINGS - 1 - key, BINDINGS - 1 - key);
        }
        let walked: Vec<u32> = ascending.iter().map(|(key, _)| *key).collect();
        let other: Vec<u32> = descending.iter().map(|(key, _)| *key).collect();
        assert_eq!(walked, other);
        assert_eq!(walked, (0..BINDINGS).collect::<Vec<_>>());
    }

    #[test]
    fn get_probes_a_string_stack_with_a_borrowed_str() {
        // The Borrow-generic lookup: an owned-`String` stack resolves from
        // a `&str` probe with no allocation — the name-resolution hot path.
        let mut s: ScopeStack<String, i32> = ScopeStack::new();
        s.insert("count".to_string(), 7);
        assert_eq!(s.get("count"), Some(&7));
        assert!(s.top_contains("count"));
        assert_eq!(s.get("ghost"), None);
    }

    #[test]
    fn retain_drops_by_value_across_all_frames() {
        // Two entries reference value 7; a reassignment of entity 7 must
        // clear both, even the one proven in an outer frame.
        let mut s = ScopeStack::new();
        s.insert(1u32, 7u32);
        s.push();
        s.insert(2u32, 7u32);
        s.insert(3u32, 9u32);
        s.retain(|_k, v| *v != 7);
        assert_eq!(s.get(&2), None);
        assert_eq!(s.get(&3), Some(&9));
        s.pop();
        assert_eq!(s.get(&1), None);
    }
}
