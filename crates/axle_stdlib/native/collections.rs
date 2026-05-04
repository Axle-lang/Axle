//! Collections framework — fast single-threaded types and their
//! mutex-protected siblings.
//!
//! The split is the audit's §1.7 fix: `ArrayList<T>` was previously
//! the only shape, and it carried `Arc<Mutex<Vec<T>>>`, paying a
//! mutex on every operation even in single-thread code (~10-20× slower
//! than a bare `Vec<T>`). The redesign exposes:
//!
//! * [`List<T>`] / [`Map<K, V>`] / [`Set<T>`] — single-threaded fast
//!   path. Backed by a plain `Vec<T>` / `StdHashMap` / `StdHashSet`,
//!   `&mut self` mutators, no atomics, no locks. The right default
//!   for everything that doesn't escape the originating thread.
//! * [`ConcurrentList<T>`] / [`ConcurrentMap<K, V>`] /
//!   [`ConcurrentSet<T>`] — thread-safe via `Arc<Mutex<…>>`.
//!   `Clone` shares the same backing store; `&self` mutators acquire
//!   the lock per call. Use these when the collection is shared
//!   across `spawn` workers.
//!
//! `ArrayList<T>` / `HashMap<T>` / `HashSet<T>` are kept as type
//! aliases pointing at the `Concurrent*` shapes — the existing
//! callers haven't been migrated yet, and the alias keeps the user-
//! facing name stable while the .axle-side stdlib redesign (Phase 5)
//! decides which name surfaces in user code.

use std::collections::{HashMap as StdHashMap, HashSet as StdHashSet};
use std::hash::Hash;
use std::sync::Arc;

// ── Single-threaded, mutex-free shapes ────────────────────────────────────

/// Dynamic array list — single-threaded, no synchronisation. Use
/// when the list is owned by a single owning scope; pass by
/// `&mut self` reference to mutate.
#[derive(Debug, Clone, Default)]
pub struct List<T> {
    inner: Vec<T>,
}

impl<T> List<T> {
    pub fn new() -> Self {
        Self { inner: Vec::new() }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Vec::with_capacity(capacity),
        }
    }

    pub fn add(&mut self, element: T) {
        self.inner.push(element);
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn size(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.inner.get(index)
    }

    pub fn set(&mut self, index: usize, element: T) -> Option<T> {
        if index < self.inner.len() {
            Some(std::mem::replace(&mut self.inner[index], element))
        } else {
            None
        }
    }

    pub fn insert(&mut self, index: usize, element: T) {
        if index <= self.inner.len() {
            self.inner.insert(index, element);
        }
    }

    pub fn remove_at(&mut self, index: usize) -> Option<T> {
        if index < self.inner.len() {
            Some(self.inner.remove(index))
        } else {
            None
        }
    }

    pub fn as_slice(&self) -> &[T] {
        &self.inner
    }

    pub fn into_vec(self) -> Vec<T> {
        self.inner
    }
}

impl<T: PartialEq> List<T> {
    pub fn contains(&self, element: &T) -> bool {
        self.inner.contains(element)
    }

    pub fn index_of(&self, element: &T) -> Option<usize> {
        self.inner.iter().position(|x| x == element)
    }

    pub fn remove(&mut self, element: &T) -> bool {
        if let Some(pos) = self.inner.iter().position(|x| x == element) {
            self.inner.remove(pos);
            true
        } else {
            false
        }
    }
}

/// Hash map — single-threaded, no synchronisation. Same backing
/// store as `std::collections::HashMap`, just with a stable wrapper
/// API matching the rest of the stdlib `Map` / `Set` family.
#[derive(Debug, Clone, Default)]
pub struct Map<K, V> {
    inner: StdHashMap<K, V>,
}

impl<K: Eq + Hash, V> Map<K, V> {
    pub fn new() -> Self {
        Self {
            inner: StdHashMap::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: StdHashMap::with_capacity(capacity),
        }
    }

    pub fn put(&mut self, key: K, value: V) -> Option<V> {
        self.inner.insert(key, value)
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.inner.get(key)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.inner.remove(key)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.inner.contains_key(key)
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn size(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Map<K, V> {
    pub fn keys(&self) -> Vec<K> {
        self.inner.keys().cloned().collect()
    }

    pub fn values(&self) -> Vec<V> {
        self.inner.values().cloned().collect()
    }
}

/// Hash set — single-threaded, no synchronisation.
#[derive(Debug, Clone, Default)]
pub struct Set<T> {
    inner: StdHashSet<T>,
}

impl<T: Eq + Hash> Set<T> {
    pub fn new() -> Self {
        Self {
            inner: StdHashSet::new(),
        }
    }

    pub fn add(&mut self, element: T) -> bool {
        self.inner.insert(element)
    }

    pub fn remove(&mut self, element: &T) -> bool {
        self.inner.remove(element)
    }

    pub fn contains(&self, element: &T) -> bool {
        self.inner.contains(element)
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn size(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

impl<T: Eq + Hash + Clone> Set<T> {
    pub fn elements(&self) -> Vec<T> {
        self.inner.iter().cloned().collect()
    }
}

// ── Mutex-protected, multi-thread-safe shapes ─────────────────────────────

/// Dynamic array list — thread-safe via `Arc<Mutex<…>>`. `Clone`
/// shares the same backing store; every method acquires the lock,
/// so prefer [`List<T>`] when the collection lives on one thread.
#[derive(Clone)]
pub struct ConcurrentList<T> {
    inner: Arc<parking_lot::Mutex<Vec<T>>>,
}

impl<T: Clone> ConcurrentList<T> {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(Vec::new())),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(Vec::with_capacity(capacity))),
        }
    }

    pub fn add(&self, element: T) {
        self.inner.lock().push(element);
    }

    pub fn remove(&self, element: &T) -> bool
    where
        T: PartialEq,
    {
        let mut vec = self.inner.lock();
        if let Some(pos) = vec.iter().position(|x| x == element) {
            vec.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn get(&self, index: usize) -> Option<T> {
        self.inner.lock().get(index).cloned()
    }

    pub fn set(&self, index: usize, element: T) -> Option<T> {
        let mut vec = self.inner.lock();
        if index < vec.len() {
            Some(std::mem::replace(&mut vec[index], element))
        } else {
            None
        }
    }

    pub fn insert(&self, index: usize, element: T) {
        let mut vec = self.inner.lock();
        if index <= vec.len() {
            vec.insert(index, element);
        }
    }

    pub fn remove_at(&self, index: usize) -> Option<T> {
        let mut vec = self.inner.lock();
        if index < vec.len() {
            Some(vec.remove(index))
        } else {
            None
        }
    }

    pub fn contains(&self, element: &T) -> bool
    where
        T: PartialEq,
    {
        self.inner.lock().contains(element)
    }

    pub fn size(&self) -> usize {
        self.inner.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().is_empty()
    }

    pub fn clear(&self) {
        self.inner.lock().clear();
    }

    pub fn index_of(&self, element: &T) -> Option<usize>
    where
        T: PartialEq,
    {
        self.inner.lock().iter().position(|x| x == element)
    }
}

impl<T: Clone> Default for ConcurrentList<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Hash map — thread-safe via `Arc<Mutex<…>>`. Prefer [`Map<K, V>`]
/// when the map lives on one thread.
#[derive(Clone)]
pub struct ConcurrentMap<K, V> {
    inner: Arc<parking_lot::Mutex<StdHashMap<K, V>>>,
}

impl<K: Eq + Hash + Clone, V: Clone> ConcurrentMap<K, V> {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(StdHashMap::new())),
        }
    }

    pub fn put(&self, key: K, value: V) -> Option<V> {
        self.inner.lock().insert(key, value)
    }

    pub fn get(&self, key: &K) -> Option<V> {
        self.inner.lock().get(key).cloned()
    }

    pub fn remove(&self, key: &K) -> Option<V> {
        self.inner.lock().remove(key)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.inner.lock().contains_key(key)
    }

    pub fn keys(&self) -> Vec<K> {
        self.inner.lock().keys().cloned().collect()
    }

    pub fn values(&self) -> Vec<V> {
        self.inner.lock().values().cloned().collect()
    }

    pub fn clear(&self) {
        self.inner.lock().clear();
    }

    pub fn size(&self) -> usize {
        self.inner.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().is_empty()
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Default for ConcurrentMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

/// Hash set — thread-safe via `Arc<Mutex<…>>`. Prefer [`Set<T>`]
/// when the set lives on one thread.
#[derive(Clone)]
pub struct ConcurrentSet<T> {
    inner: Arc<parking_lot::Mutex<StdHashSet<T>>>,
}

impl<T: Eq + Hash + Clone> ConcurrentSet<T> {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(StdHashSet::new())),
        }
    }

    pub fn add(&self, element: T) -> bool {
        self.inner.lock().insert(element)
    }

    pub fn remove(&self, element: &T) -> bool {
        self.inner.lock().remove(element)
    }

    pub fn contains(&self, element: &T) -> bool {
        self.inner.lock().contains(element)
    }

    pub fn clear(&self) {
        self.inner.lock().clear();
    }

    pub fn size(&self) -> usize {
        self.inner.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().is_empty()
    }

    pub fn elements(&self) -> Vec<T> {
        self.inner.lock().iter().cloned().collect()
    }
}

impl<T: Eq + Hash + Clone> Default for ConcurrentSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

// ── Backwards-compatible aliases ──────────────────────────────────────────
//
// The user-facing `axle_stdlib::ArrayList` / `HashMap` / `HashSet` names
// keep their previous behaviour (mutex-protected). When the .axle-side
// stdlib redesign (Phase 5) wires real impls to these symbols, callers
// can opt into the fast `List` / `Map` / `Set` shapes by name. Removing
// the aliases happens once user code has been audited for the cost.

pub type ArrayList<T> = ConcurrentList<T>;
pub type HashMap<K, V> = ConcurrentMap<K, V>;
pub type HashSet<T> = ConcurrentSet<T>;

#[cfg(test)]
mod tests {
    use super::*;

    // ── Single-threaded shapes ───────────────────────────────────────────

    #[test]
    fn list_add_get_size_contains() {
        let mut list: List<i32> = List::new();
        list.add(1);
        list.add(2);
        list.add(3);
        assert_eq!(list.size(), 3);
        assert_eq!(list.get(1), Some(&2));
        assert!(list.contains(&2));
    }

    #[test]
    fn list_set_replaces_in_place() {
        let mut list: List<i32> = List::new();
        list.add(10);
        list.add(20);
        let prev = list.set(1, 99);
        assert_eq!(prev, Some(20));
        assert_eq!(list.get(1), Some(&99));
    }

    #[test]
    fn list_remove_by_value_returns_bool() {
        let mut list: List<i32> = List::new();
        list.add(1);
        list.add(2);
        list.add(3);
        assert!(list.remove(&2));
        assert!(!list.remove(&42));
        assert_eq!(list.size(), 2);
    }

    #[test]
    fn list_remove_at_returns_value() {
        let mut list: List<i32> = List::new();
        list.add(10);
        list.add(20);
        list.add(30);
        assert_eq!(list.remove_at(1), Some(20));
        assert_eq!(list.size(), 2);
        assert_eq!(list.get(0), Some(&10));
        assert_eq!(list.get(1), Some(&30));
    }

    #[test]
    fn list_clear_empties() {
        let mut list: List<i32> = List::new();
        list.add(1);
        list.add(2);
        list.clear();
        assert_eq!(list.size(), 0);
        assert!(list.is_empty());
    }

    #[test]
    fn list_index_of_finds_first_match() {
        let mut list: List<i32> = List::new();
        list.add(1);
        list.add(2);
        list.add(2);
        assert_eq!(list.index_of(&2), Some(1));
        assert_eq!(list.index_of(&7), None);
    }

    #[test]
    fn map_put_get_remove() {
        let mut map: Map<String, i32> = Map::new();
        map.put("one".to_string(), 1);
        map.put("two".to_string(), 2);
        assert_eq!(map.get(&"one".to_string()), Some(&1));
        assert_eq!(map.size(), 2);
        let removed = map.remove(&"one".to_string());
        assert_eq!(removed, Some(1));
        assert_eq!(map.size(), 1);
    }

    #[test]
    fn map_keys_and_values_cloned() {
        let mut map: Map<String, i32> = Map::new();
        map.put("a".to_string(), 1);
        map.put("b".to_string(), 2);
        let mut keys = map.keys();
        let mut values = map.values();
        keys.sort();
        values.sort();
        assert_eq!(keys, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(values, vec![1, 2]);
    }

    #[test]
    fn set_add_dedups() {
        let mut set: Set<i32> = Set::new();
        assert!(set.add(1));
        assert!(set.add(2));
        assert!(!set.add(1)); // duplicate
        assert_eq!(set.size(), 2);
        assert!(set.contains(&1));
    }

    // ── Mutex-protected shapes ───────────────────────────────────────────

    #[test]
    fn concurrent_list_basic() {
        let list: ConcurrentList<i32> = ConcurrentList::new();
        list.add(1);
        list.add(2);
        list.add(3);
        assert_eq!(list.size(), 3);
        assert_eq!(list.get(1), Some(2));
        assert!(list.contains(&2));
    }

    #[test]
    fn concurrent_list_clone_shares_storage() {
        let a: ConcurrentList<i32> = ConcurrentList::new();
        let b = a.clone();
        a.add(42);
        // Both views see the same backing Vec.
        assert_eq!(b.size(), 1);
        assert_eq!(b.get(0), Some(42));
    }

    #[test]
    fn concurrent_map_basic() {
        let map: ConcurrentMap<String, i32> = ConcurrentMap::new();
        map.put("one".to_string(), 1);
        map.put("two".to_string(), 2);
        assert_eq!(map.get(&"one".to_string()), Some(1));
        assert_eq!(map.size(), 2);
    }

    #[test]
    fn concurrent_set_basic() {
        let set: ConcurrentSet<i32> = ConcurrentSet::new();
        set.add(1);
        set.add(2);
        set.add(1); // Duplicate
        assert_eq!(set.size(), 2);
        assert!(set.contains(&1));
    }

    #[test]
    fn arraylist_alias_resolves_to_concurrent_list() {
        // Backwards-compat alias — preserves the previous user-facing
        // shape (mutex-protected) until the .axle stdlib redesign
        // explicitly migrates each call site to either List or
        // ConcurrentList.
        let list: ArrayList<i32> = ArrayList::new();
        list.add(7);
        let cloned: ConcurrentList<i32> = list.clone();
        assert_eq!(cloned.get(0), Some(7));
    }
}
