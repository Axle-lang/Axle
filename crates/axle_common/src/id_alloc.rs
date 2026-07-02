//! Monotonic id allocator — the generic mechanism behind every fresh-id
//! minter in the compiler (HIR node ids, locals, params, codegen thunks).
//!
//! `fresh()` is the ONLY place the high-water mark advances, so the
//! increment can never be forgotten — the failure mode of the open-coded
//! `*cursor += 1` pattern, where a dropped bump silently re-issues an id
//! and corrupts anything keyed on id identity (a GEP, an alloca, a
//! node-id-keyed analysis). Generic over the newtype `Id`, so a `LocalId`
//! allocator can never hand out a `HirNodeId`.

use std::marker::PhantomData;

/// Hands out strictly increasing ids of newtype `Id`, seeded at a given
/// high-water mark. Language-agnostic: `Id` is any `From<u32>` newtype.
#[derive(Debug)]
pub struct IdAllocator<Id> {
    next: u32,
    _id: PhantomData<fn() -> Id>,
}

impl<Id> IdAllocator<Id> {
    /// Seed the allocator at `next` — the next value it will hand out.
    pub fn new(next: u32) -> Self {
        Self {
            next,
            _id: PhantomData,
        }
    }

    /// The next id value that would be handed out — the current
    /// high-water mark. Used to sync a second counter, or to publish the
    /// mark back onto a program after a detached minting session.
    pub fn high_water(&self) -> u32 {
        self.next
    }
}

impl<Id: From<u32>> IdAllocator<Id> {
    /// Mint a fresh id and advance the high-water mark. The sole bump.
    ///
    /// # Panics
    /// On `u32` exhaustion (4 billion ids) — an aliased id would corrupt a
    /// downstream index, so failing loud is the correct floor (CONV-022).
    pub fn fresh(&mut self) -> Id {
        let id = Id::from(self.next);
        self.next = self
            .next
            .checked_add(1)
            .expect("id u32 space exhausted while minting a fresh id");
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Tid(u32);
    impl From<u32> for Tid {
        fn from(v: u32) -> Self {
            Tid(v)
        }
    }

    #[test]
    fn test_id_allocator_fresh_advances_high_water() {
        let mut a: IdAllocator<Tid> = IdAllocator::new(3);
        assert_eq!(a.fresh(), Tid(3));
        assert_eq!(a.fresh(), Tid(4));
        assert_eq!(a.high_water(), 5);
    }

    #[test]
    fn test_id_allocator_seeds_at_given_mark() {
        let a: IdAllocator<Tid> = IdAllocator::new(0);
        assert_eq!(a.high_water(), 0);
    }
}
