//! Collections framework
//!
//! Provides List, Map, Set interfaces with concrete implementations.

use std::collections::{HashMap as StdHashMap, HashSet as StdHashSet};
use std::hash::Hash;
use std::sync::Arc;

/// Dynamic array list
#[derive(Clone)]
pub struct ArrayList<T> {
    inner: Arc<parking_lot::Mutex<Vec<T>>>,
}

impl<T: Clone> ArrayList<T> {
    /// Create new empty list
    pub fn new() -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(Vec::new())),
        }
    }

    /// Create with initial capacity
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(Vec::with_capacity(capacity))),
        }
    }

    /// Add element
    pub fn add(&self, element: T) {
        self.inner.lock().push(element);
    }

    /// Remove element (first occurrence)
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

    /// Get element at index
    pub fn get(&self, index: usize) -> Option<T> {
        self.inner.lock().get(index).cloned()
    }

    /// Set element at index
    pub fn set(&self, index: usize, element: T) -> Option<T> {
        let mut vec = self.inner.lock();
        if index < vec.len() {
            Some(std::mem::replace(&mut vec[index], element))
        } else {
            None
        }
    }

    /// Insert element at index
    pub fn insert(&self, index: usize, element: T) {
        let mut vec = self.inner.lock();
        if index <= vec.len() {
            vec.insert(index, element);
        }
    }

    /// Remove element at index
    pub fn remove_at(&self, index: usize) -> Option<T> {
        let mut vec = self.inner.lock();
        if index < vec.len() {
            Some(vec.remove(index))
        } else {
            None
        }
    }

    /// Check if contains element
    pub fn contains(&self, element: &T) -> bool
    where
        T: PartialEq,
    {
        self.inner.lock().contains(element)
    }

    /// Get size
    pub fn size(&self) -> usize {
        self.inner.lock().len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.inner.lock().is_empty()
    }

    /// Clear all elements
    pub fn clear(&self) {
        self.inner.lock().clear();
    }

    /// Find index of element
    pub fn index_of(&self, element: &T) -> Option<usize>
    where
        T: PartialEq,
    {
        self.inner.lock().iter().position(|x| x == element)
    }
}

impl<T: Clone> Default for ArrayList<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Hash map
#[derive(Clone)]
pub struct HashMap<K, V> {
    inner: Arc<parking_lot::Mutex<StdHashMap<K, V>>>,
}

impl<K: Eq + Hash + Clone, V: Clone> HashMap<K, V> {
    /// Create new empty map
    pub fn new() -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(StdHashMap::new())),
        }
    }

    /// Insert key-value pair
    pub fn put(&self, key: K, value: V) -> Option<V> {
        self.inner.lock().insert(key, value)
    }

    /// Get value by key
    pub fn get(&self, key: &K) -> Option<V> {
        self.inner.lock().get(key).cloned()
    }

    /// Remove by key
    pub fn remove(&self, key: &K) -> Option<V> {
        self.inner.lock().remove(key)
    }

    /// Check if contains key
    pub fn contains_key(&self, key: &K) -> bool {
        self.inner.lock().contains_key(key)
    }

    /// Get all keys
    pub fn keys(&self) -> Vec<K> {
        self.inner.lock().keys().cloned().collect()
    }

    /// Get all values
    pub fn values(&self) -> Vec<V> {
        self.inner.lock().values().cloned().collect()
    }

    /// Clear map
    pub fn clear(&self) {
        self.inner.lock().clear();
    }

    /// Get size
    pub fn size(&self) -> usize {
        self.inner.lock().len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.inner.lock().is_empty()
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Default for HashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

/// Hash set
#[derive(Clone)]
pub struct HashSet<T> {
    inner: Arc<parking_lot::Mutex<StdHashSet<T>>>,
}

impl<T: Eq + Hash + Clone> HashSet<T> {
    /// Create new empty set
    pub fn new() -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(StdHashSet::new())),
        }
    }

    /// Add element
    pub fn add(&self, element: T) -> bool {
        self.inner.lock().insert(element)
    }

    /// Remove element
    pub fn remove(&self, element: &T) -> bool {
        self.inner.lock().remove(element)
    }

    /// Check if contains
    pub fn contains(&self, element: &T) -> bool {
        self.inner.lock().contains(element)
    }

    /// Clear all elements
    pub fn clear(&self) {
        self.inner.lock().clear();
    }

    /// Get size
    pub fn size(&self) -> usize {
        self.inner.lock().len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.inner.lock().is_empty()
    }

    /// Get all elements
    pub fn elements(&self) -> Vec<T> {
        self.inner.lock().iter().cloned().collect()
    }
}

impl<T: Eq + Hash + Clone> Default for HashSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_arraylist() {
        let list: ArrayList<i32> = ArrayList::new();
        list.add(1);
        list.add(2);
        list.add(3);

        assert_eq!(list.size(), 3);
        assert_eq!(list.get(1), Some(2));
        assert!(list.contains(&2));
    }

    #[test]
    fn test_hashmap() {
        let map: HashMap<String, i32> = HashMap::new();
        map.put("one".to_string(), 1);
        map.put("two".to_string(), 2);

        assert_eq!(map.get(&"one".to_string()), Some(1));
        assert_eq!(map.size(), 2);
    }

    #[test]
    fn test_hashset() {
        let set: HashSet<i32> = HashSet::new();
        set.add(1);
        set.add(2);
        set.add(1); // Duplicate

        assert_eq!(set.size(), 2);
        assert!(set.contains(&1));
    }
}
