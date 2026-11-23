//! What an allocation releases when its constructor raises.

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
