//! Write-once containers — the freeze invariant as a TYPE, not a runtime
//! flag.
//!
//! A table that is filled in one pass and read (by index / key) in later
//! passes must never be mutated after the readers start, or an index/key
//! already observed shifts and the binary silently corrupts (CONV-027).
//! Today sema's `IdTable` and codegen's `ModuleCg` each hand-roll this with
//! a `frozen: bool` + an `assert!(!frozen)` in every mutator — a *runtime*
//! guard that fires only if the bug is hit at run time.
//!
//! These containers make it a *compile* error instead: the open container
//! exposes `insert` / `push`; [`OpenMap::freeze`] / [`OpenVec::freeze`]
//! **consume** it and hand back a `Frozen*` view that has no mutator at
//! all, so a post-freeze write does not type-check. The write-once
//! contract is enforced by the borrow checker, not by a panic.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

/// Open (mutable) write-once map — insert until [`Self::freeze`].
#[derive(Debug, Clone)]
pub struct OpenMap<K, V>(HashMap<K, V>);

/// Read-only view of a frozen map, minted by [`OpenMap::freeze`]. Carries
/// no `insert`, so the write-once contract is a compile-time guarantee.
#[derive(Debug, Clone)]
pub struct FrozenMap<K, V>(HashMap<K, V>);

impl<K: Eq + Hash, V> OpenMap<K, V> {
    /// An empty open map.
    pub fn new() -> Self {
        Self(HashMap::new())
    }

    /// Insert `k → v`, returning the displaced value if `k` was present.
    pub fn insert(&mut self, k: K, v: V) -> Option<V> {
        self.0.insert(k, v)
    }

    /// Read a value while still open (readers may run before the freeze).
    pub fn get<Q>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.0.get(k)
    }

    /// `true` when `k` is already bound.
    pub fn contains_key<Q>(&self, k: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.0.contains_key(k)
    }

    /// Number of bound keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `true` when no key is bound.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Consume the open map and hand back its read-only frozen view. After
    /// this, no further insert is expressible.
    pub fn freeze(self) -> FrozenMap<K, V> {
        FrozenMap(self.0)
    }
}

impl<K: Eq + Hash, V> Default for OpenMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash, V> FrozenMap<K, V> {
    /// Read a value.
    pub fn get<Q>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.0.get(k)
    }

    /// `true` when `k` is bound.
    pub fn contains_key<Q>(&self, k: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.0.contains_key(k)
    }

    /// Number of bound keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `true` when no key is bound.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Open (mutable) write-once vec — push until [`Self::freeze`]. The push
/// returns the assigned index, so a dense-id table (index == id) is filled
/// without a separate counter.
#[derive(Debug, Clone)]
pub struct OpenVec<T>(Vec<T>);

/// Read-only view of a frozen vec, minted by [`OpenVec::freeze`]. Carries
/// no `push`, so the index of every element is stable by construction.
#[derive(Debug, Clone)]
pub struct FrozenVec<T>(Vec<T>);

impl<T> OpenVec<T> {
    /// An empty open vec.
    pub fn new() -> Self {
        Self(Vec::new())
    }

    /// Push `v` and return its index (its stable id once frozen).
    pub fn push(&mut self, v: T) -> usize {
        let idx = self.0.len();
        self.0.push(v);
        idx
    }

    /// Read the element at `idx` while still open.
    pub fn get(&self, idx: usize) -> Option<&T> {
        self.0.get(idx)
    }

    /// Number of elements.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Consume the open vec and hand back its read-only frozen view.
    pub fn freeze(self) -> FrozenVec<T> {
        FrozenVec(self.0)
    }
}

impl<T> Default for OpenVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FrozenVec<T> {
    /// Read the element at `idx`.
    pub fn get(&self, idx: usize) -> Option<&T> {
        self.0.get(idx)
    }

    /// Number of elements.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterate the elements in index order.
    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_open_map_insert_then_freeze_reads_back() {
        let mut m: OpenMap<String, u32> = OpenMap::new();
        m.insert("a".into(), 1);
        m.insert("b".into(), 2);
        assert!(m.contains_key("a"));
        let f = m.freeze();
        assert_eq!(f.get("a"), Some(&1));
        assert_eq!(f.get("b"), Some(&2));
        assert_eq!(f.get("missing"), None);
        assert_eq!(f.len(), 2);
    }

    #[test]
    fn test_open_vec_push_returns_stable_index() {
        let mut v: OpenVec<&str> = OpenVec::new();
        assert_eq!(v.push("zero"), 0);
        assert_eq!(v.push("one"), 1);
        let f = v.freeze();
        assert_eq!(f.get(0), Some(&"zero"));
        assert_eq!(f.get(1), Some(&"one"));
        assert_eq!(f.iter().count(), 2);
    }

    // A post-freeze `insert` / `push` does not compile — the frozen views
    // expose no mutator. That property is the whole point; it is verified
    // by the absence of those methods on `FrozenMap` / `FrozenVec`, not by
    // a runtime assertion.
}
