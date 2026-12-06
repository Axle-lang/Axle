//! The sharded per-key lock registry behind `synchronized`.
//!
//! Entry: the three C entries ([`super::entries`]) reach a key's shard through
//! [`Registry::shard_of`] and mutate its map only under that shard's lock.
//! Exit: an entry lives exactly as long as it has outstanding acquisitions
//! (`refs`), and an evicted free lock is parked in the shard's spares for the
//! next key.

use alloc::sync::Arc;
#[cfg(any(debug_assertions, test))]
use core::sync::atomic::AtomicU64;
use std::collections::HashMap;

use crate::hash::FxBuildHasher;
use crate::sync::Mutex;
use crate::wait::TaskLock;

/// Total `axle_mutex_lock` calls: one per `synchronized` entry, blocking or not.
/// Debug and test only, so a release build pays no atomic traffic for it.
#[cfg(any(debug_assertions, test))]
pub(super) static LOCKS: AtomicU64 = AtomicU64::new(0);

/// Total `axle_mutex_unlock` calls that released a hold; equals [`LOCKS`] at
/// exit of a well-formed program. Debug and test only, like [`LOCKS`].
#[cfg(any(debug_assertions, test))]
pub(super) static UNLOCKS: AtomicU64 = AtomicU64::new(0);

/// A live registry slot: the shared per-key state plus a `refs` liveness count.
///
/// `refs` is the number of `axle_mutex_lock` calls on this key not yet balanced
/// by an `axle_mutex_unlock`, mutated only under the shard lock. At zero the
/// slot is evicted, so the map never outgrows the concurrently held lock set.
pub(super) struct Entry {
    pub(super) state: Arc<TaskLock>,
    pub(super) refs: u64,
}

/// Number of independent registry shards, a power of two so
/// [`crate::shard::index`] is a shift. Spreads concurrently live distinct keys
/// across separate maps and locks at no per-shard bookkeeping cost.
pub(super) const MUTEX_SHARD_COUNT: usize = 16;

/// Live entries one shard may hold before a debug build flags a runaway
/// concurrent fan-out. A tripwire, not a limit: the registry self-evicts.
pub(super) const MAX_LIVE_ENTRIES_PER_SHARD: usize = 65_536;

/// One shard's table, on the crate's seedless hasher rather than `RandomState`:
/// the key is a heap address this process minted, never anything a program's
/// input reaches, and the seeded default costs an entropy read plus SipHash on
/// a lookup taken at every lock and unlock. When that trade stops holding is in
/// [`crate::hash`].
type ShardMap = HashMap<usize, Entry, FxBuildHasher>;

/// How many evicted locks a shard keeps for the next key it sees: enough that a
/// loop entering one monitor at a time never allocates, few enough that the
/// spares never outweigh the live entries.
pub(super) const SPARE_LOCKS_PER_SHARD: usize = 4;

/// One shard: its live keys, and the locks evicted free and unshared.
///
/// The spares keep an uncontended `synchronized` off the allocator: every entry
/// on an unheld key creates its slot and the matching exit evicts it.
pub(super) struct Shard {
    pub(super) map: ShardMap,
    pub(super) spare: Vec<Arc<TaskLock>>,
}

impl Shard {
    /// Keep `lock` for reuse when it is free and nobody else holds it: an
    /// evicted entry has no acquisition outstanding, and every share of the
    /// lock is taken under this shard's lock, so a count of one cannot rise.
    pub(super) fn recycle(&mut self, lock: Arc<TaskLock>) {
        if self.spare.len() < SPARE_LOCKS_PER_SHARD
            && Arc::strong_count(&lock) == 1
            && !lock.is_locked()
        {
            self.spare.push(lock);
        }
    }
}

/// [`MUTEX_SHARD_COUNT`] independent `Mutex<Shard>`s, each contended only by the
/// keys that hash into it.
pub(super) struct Registry {
    pub(super) shards: [Mutex<Shard>; MUTEX_SHARD_COUNT],
}

impl Registry {
    /// Built at compile time, so the registry needs no `OnceLock` (see
    /// [`crate::sync`]); an empty map allocates nothing until its first insertion.
    const fn new() -> Self {
        Self {
            shards: [const {
                Mutex::new(Shard {
                    map: HashMap::with_hasher(FxBuildHasher::new()),
                    spare: Vec::new(),
                })
            }; MUTEX_SHARD_COUNT],
        }
    }

    /// The shard `key` hashes into. The spread, and why a bare `key & mask`
    /// would pile a program's addresses into one shard, is
    /// [`crate::shard::index`]'s.
    pub(super) fn shard_of(&self, key: usize) -> &Mutex<Shard> {
        &self.shards[crate::shard::index(key, MUTEX_SHARD_COUNT)]
    }
}

pub(super) static KEYS: Registry = Registry::new();
