//! Ownership of the objects held in `T[]` slots.
//!
//! Entry: the array locals of one body. Exit: the buffers whose slots solely own
//! their objects, which get `ArrayElementCleanup::DtorThenFree`; every other
//! appearance leaks rather than double-frees. `elem_ownership` answers the
//! teardown question and `elem_disqualifier` walks the body for a second name on
//! one of its objects; `owned_array_producers` is the per-callee verdict that
//! lets a buffer a call hands back enter the same proof. `element_reclaim` and
//! its `reclaim_proof` answer the stricter one an overwrite asks, where a release
//! runs mid-scope and a second name would dangle.

pub(super) mod binding_life;
pub(super) mod deferred_buffer;
pub(super) mod elem_disqualifier;
pub(super) mod elem_ownership;
pub(super) mod element_reclaim;
pub(super) mod fresh_arrays;
pub(super) mod owned_array_producers;
pub(super) mod reclaim_proof;
