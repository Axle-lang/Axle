//! What an allocation releases when its constructor raises.

use crate::ty::Tier;

/// The release the unwind edge of a `new`-allocation runs on the block it
/// obtained, when the constructor it invokes raises.
///
/// The block exists before the constructor runs and no local names it yet, so
/// no owned-local cleanup can reach it: the allocation itself owes it back, or
/// nobody does. Whether it owes it combines two stamped facts — the storage
/// tier the node's variant pins, and the constructor's
/// [`crate::HirFunction::unwind_owner`] — and that combination is concluded
/// once, by `axle_sema`'s `hir_analyses::abandoned_release`, so the plain `new`
/// lowering and the `spawn new` thunk transcribe one verdict.
///
/// Carried on the allocation's [`crate::UnwindEdge`], beside the cleanups the
/// same edge replays.
///
/// # Which way "conservative" runs
///
/// [`AbandonedBlockRelease::Withheld`] is the default and releases nothing. It
/// protects against freeing a block the constructor parked in a field, a
/// collection or a callee before raising — a use-after-free — and costs a leak
/// of the block on the throwing path only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AbandonedBlockRelease {
    /// Nothing is released: the frame or the arena reclaims the storage, the
    /// constructor may have left a copy of `self` behind, or no analysis
    /// answered for the site.
    #[default]
    Withheld,
    /// A plain heap block, returned with the `free` its scope exit uses.
    HeapFree,
    /// A refcounted block, returned through the release of an unconstructed
    /// shared payload: its header is one the plain `free` would not match.
    SharedRelease,
}

impl Tier {
    /// The release that returns a block of this tier when the allocation owns
    /// it and its constructor raises.
    ///
    /// A heap block is the allocation's own to free, and a shared block goes
    /// back through the refcounted release because its payload carries a header
    /// the plain `free` would not match. The frame reclaims a stack slot and the
    /// arena rewinds, so neither has a release to owe.
    pub fn abandoned_block_release(self) -> AbandonedBlockRelease {
        match self {
            Tier::Heap => AbandonedBlockRelease::HeapFree,
            Tier::Shared => AbandonedBlockRelease::SharedRelease,
            Tier::Stack | Tier::Arena => AbandonedBlockRelease::Withheld,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the two heap tiers owe their block back: a frame slot handed to
    /// `free` is an address that never came from the allocator, and a shared
    /// payload handed to it misses its header.
    #[test]
    fn test_abandoned_block_release_names_the_release_of_each_tier() {
        let cases = [
            (Tier::Heap, AbandonedBlockRelease::HeapFree),
            (Tier::Shared, AbandonedBlockRelease::SharedRelease),
            (Tier::Stack, AbandonedBlockRelease::Withheld),
            (Tier::Arena, AbandonedBlockRelease::Withheld),
        ];
        for (tier, release) in cases {
            assert_eq!(tier.abandoned_block_release(), release, "{tier:?}");
        }
    }
}
