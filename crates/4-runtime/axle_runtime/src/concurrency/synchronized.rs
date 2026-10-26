//! Runtime mutex primitives for `synchronized (lock) { ... }` lowering.
//!
//! ## Semantics
//!
//! Per-key **re-entrant** mutex with `synchronized` semantics, owned by the
//! running **task** — or, outside any task, by the thread's own frame
//! ([`crate::wait::Holder`]). The owner can re-enter without waiting; any other
//! holder waits until the owner's reentrance count drops to zero, and waits the
//! way every primitive of this runtime does: a task parks and hands its carrier
//! to the next task, a plain frame drives its loop.
//!
//! Owning by task is not a refinement. A carrier runs many tasks on one
//! thread, so a lock owned by the thread would let a second task of that
//! carrier walk into a critical section the first is parked in — the owner
//! check would read "same thread, re-entrance" — and its unlock would then
//! release the first task's hold. Blocking the thread on contention would be
//! the other failure: the owner, parked on the same carrier, could never run
//! to its unlock.
//!
//! Three `#[no_mangle]` symbols back the codegen ([`entries`]):
//!
//! ```text
//!   axle_mutex_lock(lock_ptr)     // may block
//!   axle_mutex_unlock(lock_ptr)
//!   axle_mutex_destroy(lock_ptr)  // keeps a still-acquired entry
//! ```
//!
//! The `lock_ptr` is an opaque key — the runtime never dereferences it. One
//! lock per live key, in independent shards ([`registry`], [`crate::shard::index`]),
//! so distinct keys do not serialise behind one registry lock.
//!
//! Debug-only counters (`LOCKS` / `UNLOCKS`, compiled in only under
//! `debug_assertions` or `test`) record that every `synchronized` entry issues
//! exactly one lock and exactly one unlock; the module's tests assert the
//! balance. A release build compiles them out, so they add no atomic traffic to
//! the hot path.
//!
//! ## Lifetime of registry entries
//!
//! Each map entry carries a `refs` liveness count: the number of
//! `axle_mutex_lock` calls on that key not yet balanced by an
//! `axle_mutex_unlock`. The final unlock (count back to zero) evicts the entry.
//! The registry is therefore bounded by the number of locks held
//! **concurrently**, not by the total number of distinct lock addresses ever
//! seen — a long-running program that mints fresh monitors does not leak.
//! Debug builds assert against a live-entry cap per shard
//! ([`registry::MAX_LIVE_ENTRIES_PER_SHARD`]) as a tripwire for a runaway
//! concurrent fan-out.
//!
//! An evicted lock that is free and unshared goes to its shard's few spares,
//! and the next new key takes one: an uncontended `synchronized` neither
//! allocates on entry nor frees on exit.

#[path = "synchronized/entries.rs"]
mod entries;
#[path = "synchronized/registry.rs"]
mod registry;
#[cfg(test)]
#[path = "synchronized/tests.rs"]
mod tests;

// The `#[no_mangle]` entries are exported whatever the module's visibility; the
// path `crate::mutex::axle_mutex_*` is what the in-crate stress test names.
#[cfg(test)]
pub(crate) use entries::{axle_mutex_destroy, axle_mutex_lock, axle_mutex_unlock};
