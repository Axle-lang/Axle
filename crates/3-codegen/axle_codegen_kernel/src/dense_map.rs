//! Dense vec-backed map keyed by an id that converts to its number — an id → slot store.
//!
//! A caller that keys state by ids minted in registration order (a write-once
//! table hands out `0, 1, 2, …`) pays a
//! `HashMap`'s probe-and-hash for what amounts to direct indexing. This
//! is that store with a `HashMap`-shaped surface (`get` / `insert` /
//! `remove`) so call sites read the same, backed by a `Vec<Option<T>>`
//! indexed directly by the key. It names no source-language type — the key
//! and the value are the caller's own — so it stays a kernel (R-09).
//!
//! A key past [`DENSE_KEY_CEILING`] is kept in a side `HashMap` instead of
//! growing the vector, so a hostile id costs one entry. A key at or below the
//! ceiling grows the vector to its index, so the allocation is bounded by the
//! ceiling and not by the key's magnitude alone.
//!
//! The `T: Copy` bound lets `Vec::resize` clone the `None` filler in O(N)
//! without invoking a user `Drop` impl; the caller's slot payloads are
//! `#[derive(Copy)]`.

use std::collections::HashMap;
use std::hash::Hash;

/// Largest key stored in the dense vector; ids minted in registration order
/// stay far below it, and a key above it takes the sparse side map.
const DENSE_KEY_CEILING: usize = 1 << 20;

/// A key the map can index by: an id its owner minted from zero upwards.
pub trait DenseKey: Copy + Eq + Hash + Into<u32> {}

impl<K: Copy + Eq + Hash + Into<u32>> DenseKey for K {}

/// Where `id` stands in the dense vector.
fn position(id: impl DenseKey) -> usize {
    let number: u32 = id.into();
    number as usize
}

/// Dense `K → T` map backed by a `Vec<Option<T>>`. Grows on insert past
/// the current end, padding with `None`; monotone keys keep that growth
/// amortised. Keys above [`DENSE_KEY_CEILING`] live in `sparse`.
pub struct DenseMap<K: DenseKey, T: Copy> {
    entries: Vec<Option<T>>,
    sparse: HashMap<K, T>,
}

impl<K: DenseKey, T: Copy> Default for DenseMap<K, T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            sparse: HashMap::new(),
        }
    }
}

impl<K: DenseKey, T: Copy> DenseMap<K, T> {
    /// `HashMap`-style lookup by reference to the key.
    pub fn get(&self, id: &K) -> Option<&T> {
        if position(*id) > DENSE_KEY_CEILING {
            return self.sparse.get(id);
        }
        self.entries.get(position(*id)).and_then(|opt| opt.as_ref())
    }

    /// `HashMap`-style insert; returns the previous occupant, if any.
    /// Grows the backing vec with `None` padding when `id` is past the
    /// current end.
    pub fn insert(&mut self, id: K, value: T) -> Option<T> {
        if position(id) > DENSE_KEY_CEILING {
            return self.sparse.insert(id, value);
        }
        let idx = position(id);
        if idx >= self.entries.len() {
            self.entries.resize(idx + 1, None);
        }
        self.entries[idx].replace(value)
    }

    /// `HashMap`-style remove by reference; returns the prior value if it
    /// was set. No vec shrink — the slot just becomes `None`.
    pub fn remove(&mut self, id: &K) -> Option<T> {
        if position(*id) > DENSE_KEY_CEILING {
            return self.sparse.remove(id);
        }
        self.entries.get_mut(position(*id)).and_then(|o| o.take())
    }

    /// Drop every entry, keeping the allocated capacity.
    ///
    /// This is the shape a per-block cache needs: the map is emptied at
    /// every block change and refilled immediately, so returning the
    /// allocation to the allocator only to ask for it again is waste.
    pub fn clear(&mut self) {
        for slot in &mut self.entries {
            *slot = None;
        }
        self.sparse.clear();
    }

    /// Number of **occupied** slots — not the length of the backing vec,
    /// which counts the `None` padding a sparse key left behind.
    ///
    /// This is the measure a rotation test must read: a `Vec`-length
    /// reading would be non-zero after a [`Self::clear`] and would report a
    /// cache that was never populated as full.
    pub fn len(&self) -> usize {
        self.entries.iter().filter(|slot| slot.is_some()).count() + self.sparse.len()
    }

    /// `true` when no slot is occupied.
    pub fn is_empty(&self) -> bool {
        self.sparse.is_empty() && self.entries.iter().all(|slot| slot.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_of_unset_key_is_none() {
        let m: DenseMap<u32, i32> = DenseMap::default();
        assert_eq!(m.get(&0), None);
        assert_eq!(m.get(&999), None);
    }

    #[test]
    fn insert_then_get_roundtrips_and_returns_prior() {
        let mut m: DenseMap<u32, _> = DenseMap::default();
        assert_eq!(m.insert(5, 42), None);
        assert_eq!(m.get(&5), Some(&42));
        // Re-insert returns the previous occupant.
        assert_eq!(m.insert(5, 7), Some(42));
        assert_eq!(m.get(&5), Some(&7));
    }

    #[test]
    fn insert_past_end_grows_with_none_padding() {
        let mut m: DenseMap<u32, _> = DenseMap::default();
        m.insert(3, 100);
        // Holes below the inserted index read as unset, not garbage.
        assert_eq!(m.get(&0), None);
        assert_eq!(m.get(&2), None);
        assert_eq!(m.get(&3), Some(&100));
    }

    #[test]
    fn clear_empties_a_populated_map_and_len_counts_occupied_slots() {
        let mut m: DenseMap<u32, _> = DenseMap::default();
        m.insert(0, 1);
        m.insert(7, 2);
        // `len` counts occupants, not the 8 backing slots the sparse key
        // grew — an implementation reading the vec length would say 8.
        assert_eq!(m.len(), 2);
        assert!(!m.is_empty());

        m.clear();
        assert_eq!(m.len(), 0, "clear must drop every entry");
        assert!(m.is_empty());
        assert_eq!(m.get(&0), None);
        assert_eq!(m.get(&7), None);
        // Refilling after a clear still works: clear must not corrupt the
        // backing store it keeps.
        m.insert(7, 3);
        assert_eq!(m.get(&7), Some(&3));
    }

    #[test]
    fn test_dense_map_a_key_near_the_u32_ceiling_is_kept_without_a_huge_vector() {
        let mut m: DenseMap<u32, _> = DenseMap::default();
        assert_eq!(m.insert(u32::MAX, 5), None);
        assert_eq!(m.insert(u32::MAX, 6), Some(5));
        assert_eq!(m.get(&u32::MAX), Some(&6));
        assert_eq!(m.len(), 1);
        assert!(m.entries.len() <= DENSE_KEY_CEILING);
        assert_eq!(m.remove(&u32::MAX), Some(6));
        assert!(m.is_empty());
    }

    #[test]
    fn remove_clears_the_slot_and_returns_prior() {
        let mut m: DenseMap<u32, _> = DenseMap::default();
        m.insert(2, 9);
        assert_eq!(m.remove(&2), Some(9));
        assert_eq!(m.get(&2), None);
        // Removing an unset slot is a None-returning no-op.
        assert_eq!(m.remove(&2), None);
        assert_eq!(m.remove(&500), None);
    }
}
