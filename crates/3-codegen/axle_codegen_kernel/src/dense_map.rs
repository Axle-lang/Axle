//! Dense vec-backed map keyed by a monotone `u32` — the back-end's
//! id → slot store.
//!
//! A back-end that keys state by ids minted in registration order
//! (`LocalId` / `ParamId` produced by sema's write-once id table) pays a
//! `HashMap`'s probe-and-hash for what amounts to direct indexing. This
//! is that store with a `HashMap`-shaped surface (`get` / `insert` /
//! `remove`) so call sites read the same, backed by a `Vec<Option<T>>`
//! indexed directly by the key. It names no HIR / Axle type — the value
//! is the caller's own `T: Copy` — so it stays L0 (R-09).
//!
//! The `T: Copy` bound lets `Vec::resize` clone the `None` filler in O(N)
//! without invoking a user `Drop` impl; the caller's slot payloads
//! (`LocalSlot` / `ParamSlot`) are `#[derive(Copy)]`.

/// Dense `u32 → T` map backed by a `Vec<Option<T>>`. Grows on insert past
/// the current end, padding with `None`; monotone keys keep that growth
/// amortised.
pub struct DenseMap<T: Copy> {
    entries: Vec<Option<T>>,
}

impl<T: Copy> Default for DenseMap<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T: Copy> DenseMap<T> {
    /// `HashMap`-style lookup by reference to the key.
    pub fn get(&self, id: &u32) -> Option<&T> {
        self.entries.get(*id as usize).and_then(|opt| opt.as_ref())
    }

    /// `HashMap`-style insert; returns the previous occupant, if any.
    /// Grows the backing vec with `None` padding when `id` is past the
    /// current end.
    pub fn insert(&mut self, id: u32, value: T) -> Option<T> {
        let idx = id as usize;
        if idx >= self.entries.len() {
            // `saturating_add` over `idx + 1`: on a 32-bit host an
            // `id == u32::MAX` sentinel would overflow `usize`. Real ids
            // are bounded far below, so the saturation never changes a
            // legal grow — it only removes the one unreachable
            // arithmetic-panic path.
            self.entries.resize(idx.saturating_add(1), None);
        }
        self.entries[idx].replace(value)
    }

    /// Bounded insert: refuse a key above `max_key` instead of allocating
    /// `max_key + 1` slots for it.
    ///
    /// [`Self::insert`] grows to whatever key it is handed, which is right
    /// for a key minted by sema's write-once id table and wrong for a key
    /// that could come from a corrupted or fuzzed input — `insert(u32::MAX,
    /// v)` allocates four billion slots. A caller that knows its own bound
    /// (`next_local_id`, the number of registered builtins) states it here
    /// and gets the out-of-range key back to diagnose.
    ///
    /// # Errors
    /// `Err(id)` when `id > max_key`; nothing is inserted and the map is
    /// left untouched.
    pub fn try_insert(&mut self, id: u32, value: T, max_key: u32) -> Result<Option<T>, u32> {
        if id > max_key {
            return Err(id);
        }
        Ok(self.insert(id, value))
    }

    /// `HashMap`-style remove by reference; returns the prior value if it
    /// was set. No vec shrink — the slot just becomes `None`.
    pub fn remove(&mut self, id: &u32) -> Option<T> {
        self.entries.get_mut(*id as usize).and_then(|o| o.take())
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
    }

    /// Number of **occupied** slots — not the length of the backing vec,
    /// which counts the `None` padding a sparse key left behind.
    ///
    /// This is the measure a rotation test must read: a `Vec`-length
    /// reading would be non-zero after a [`Self::clear`] and would report a
    /// cache that was never populated as full.
    pub fn len(&self) -> usize {
        self.entries.iter().filter(|slot| slot.is_some()).count()
    }

    /// `true` when no slot is occupied.
    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(|slot| slot.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_of_unset_key_is_none() {
        let m: DenseMap<i32> = DenseMap::default();
        assert_eq!(m.get(&0), None);
        assert_eq!(m.get(&999), None);
    }

    #[test]
    fn insert_then_get_roundtrips_and_returns_prior() {
        let mut m = DenseMap::default();
        assert_eq!(m.insert(5, 42), None);
        assert_eq!(m.get(&5), Some(&42));
        // Re-insert returns the previous occupant.
        assert_eq!(m.insert(5, 7), Some(42));
        assert_eq!(m.get(&5), Some(&7));
    }

    #[test]
    fn insert_past_end_grows_with_none_padding() {
        let mut m = DenseMap::default();
        m.insert(3, 100);
        // Holes below the inserted index read as unset, not garbage.
        assert_eq!(m.get(&0), None);
        assert_eq!(m.get(&2), None);
        assert_eq!(m.get(&3), Some(&100));
    }

    #[test]
    fn clear_empties_a_populated_map_and_len_counts_occupied_slots() {
        let mut m = DenseMap::default();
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
    fn try_insert_accepts_within_bound_and_returns_the_key_beyond_it() {
        let mut m = DenseMap::default();
        assert_eq!(m.try_insert(4, 10, 4), Ok(None), "max_key is inclusive");
        assert_eq!(m.try_insert(4, 11, 4), Ok(Some(10)));

        // Out of bounds: the key comes back and nothing is stored — the
        // point being that no allocation was made for it either.
        assert_eq!(m.try_insert(u32::MAX, 12, 4), Err(u32::MAX));
        assert_eq!(m.get(&u32::MAX), None);
        assert_eq!(m.len(), 1, "a refused insert must leave the map untouched");
    }

    #[test]
    fn remove_clears_the_slot_and_returns_prior() {
        let mut m = DenseMap::default();
        m.insert(2, 9);
        assert_eq!(m.remove(&2), Some(9));
        assert_eq!(m.get(&2), None);
        // Removing an unset slot is a None-returning no-op.
        assert_eq!(m.remove(&2), None);
        assert_eq!(m.remove(&500), None);
    }
}
