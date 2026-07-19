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

    /// `HashMap`-style remove by reference; returns the prior value if it
    /// was set. No vec shrink — the slot just becomes `None`.
    pub fn remove(&mut self, id: &u32) -> Option<T> {
        self.entries.get_mut(*id as usize).and_then(|o| o.take())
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
