//! The three `extern "C"` entries codegen calls around a `synchronized` block.
//!
//! Entry: `lock_ptr` is an opaque key the runtime never dereferences. Exit: a
//! lock leaves the registry with its last unlock, and every refusal is raised
//! only after the shard lock is dropped, because the raise touches thread-local
//! state.

use alloc::sync::Arc;
use core::ffi::c_void;
#[cfg(any(debug_assertions, test))]
use core::sync::atomic::Ordering;

use crate::refusal::{self, Door, Refusal};
use crate::wait::{self, TaskLock};

use super::registry::{Entry, Shard, KEYS, MAX_LIVE_ENTRIES_PER_SHARD};
#[cfg(any(debug_assertions, test))]
use super::registry::{LOCKS, UNLOCKS};

/// Acquire the lock associated with `lock_ptr`, waiting while another holder
/// has it: a task parks, a plain frame drives its loop. Re-entrant: the holder
/// that owns the key may lock it again without waiting.
///
/// The shard lock is taken once: an acquire that finds the key's lock free
/// takes it there and returns, and only a contended one leaves with a share to
/// wait on.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_lock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    #[cfg(any(debug_assertions, test))]
    LOCKS.fetch_add(1, Ordering::Relaxed);

    let contended = {
        let mut shard = KEYS.shard_of(key).lock();
        let Shard { map, spare } = &mut *shard;
        debug_assert!(
            map.len() < MAX_LIVE_ENTRIES_PER_SHARD,
            "mutex registry shard exceeded its live-entry cap: runaway concurrent lock fan-out?"
        );
        // Counted before the shard lock is released: a waiter that bumps `refs`
        // here keeps the entry alive across its wait, so the owner's final
        // unlock cannot evict the slot from under it.
        let entry = map.entry(key).or_insert_with(|| Entry {
            state: spare.pop().unwrap_or_else(|| Arc::new(TaskLock::new())),
            refs: 0,
        });
        entry.refs = entry.refs.saturating_add(1);
        if entry.state.try_lock() {
            return;
        }
        Arc::clone(&entry.state)
    };
    // Outside the shard lock: the wait may park this task, and every other key
    // of the shard would wait behind it. The registry never closes a lock, so
    // the wait ends only by taking it.
    let _taken = contended.lock();
}

/// Release the lock for `lock_ptr`. An unlock by a holder that does not own the
/// key (another task, a double unlock) raises `IllegalStateException` and
/// releases nothing.
///
/// The release and the liveness count move in one section of the shard lock,
/// the order the acquire takes the two locks in, and the waiter the release owes
/// a wake to is woken after it, so no other key of the shard waits on a
/// cross-thread wake.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_unlock(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;

    let mut shard = KEYS.shard_of(key).lock();
    let Some(entry) = shard.map.get_mut(&key) else {
        drop(shard);
        refusal::raise(Door::Synchronized, Refusal::UnknownLock);
        return;
    };
    let Ok(next) = entry.state.release() else {
        drop(shard);
        refusal::raise(Door::Synchronized, Refusal::NotLockHolder);
        return;
    };
    entry.refs = entry.refs.saturating_sub(1);
    if entry.refs == 0 {
        if let Some(evicted) = shard.map.remove(&key) {
            shard.recycle(evicted.state);
        }
    }
    drop(shard);

    // Counted only past the refusal, so the debug balance stays exact after a
    // rejected unlock.
    #[cfg(any(debug_assertions, test))]
    UNLOCKS.fetch_add(1, Ordering::Relaxed);
    wait::wake(next);
}

/// Remove the registry entry of `lock_ptr` once nothing holds or awaits it.
///
/// The final [`axle_mutex_unlock`] already evicts an entry, so an entry still
/// present has an outstanding acquisition, and removing it would make its
/// holder's unlock raise and let the next acquirer of a reused address walk past
/// the exclusion. Such an entry is kept and its own unlock evicts it; an unknown
/// or already-evicted key is a no-op. Retained for the runtime ABI.
///
/// # Safety
/// `lock_ptr` is used as an opaque key. It need not dereference.
#[no_mangle]
pub unsafe extern "C" fn axle_mutex_destroy(lock_ptr: *const c_void) {
    let key = lock_ptr as usize;
    let mut shard = KEYS.shard_of(key).lock();
    if shard.map.get(&key).is_some_and(|entry| entry.refs == 0) {
        shard.map.remove(&key);
    }
}
