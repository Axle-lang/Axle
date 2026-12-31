//! The first-call gate in front of the process-wide pool.
//!
//! Entry: [`pool`] starts the pool if nothing has, [`started_pool`] answers
//! only if something already did. Exit: however many callers race, exactly one
//! pool exists and every one of them is handed it.
//!
//! The two doors are the module's whole point. Starting the pool spawns OS
//! threads and latches the process's multi-threaded flag, so which callers may
//! trigger that is a design decision and not an implementation detail — see
//! [`started_pool`].

use alloc::sync::Arc;

use super::pool::{Pool, PoolLimits};
use crate::sync::PublishOnce;

/// The process-wide pool, started on the first offload and never torn down.
///
/// Lazy because starting it spawns [`PoolLimits::kept_workers`] OS threads, which a
/// program that never offloads must not pay for. [`PublishOnce`] says why not
/// a `OnceLock`, and why racing callers start one pool.
///
/// A published pool is read without a lock: [`started_pool`] runs on every
/// idle park of every event-loop thread, and a gate taken there would make
/// those parks queue behind one another.
static POOL: PublishOnce<Arc<Pool>> = PublishOnce::new();

pub(super) fn pool() -> &'static Arc<Pool> {
    // Leaked on purpose: the pool outlives every caller. The join handles are
    // dropped: nothing ever joins the process-wide pool's workers, which
    // process exit reclaims.
    POOL.get_or_build(|| Box::leak(Box::new(Pool::start(PoolLimits::PROCESS_WIDE).0)))
}

/// `true` once some offload has started the process-wide pool. Exposed for
/// the laziness guard under `tests/`, which needs its own process to observe
/// the un-started state.
#[doc(hidden)]
pub fn pool_is_started() -> bool {
    POOL.get().is_some()
}

/// The pool if some offload already started it, and `None` otherwise — the
/// door every *probe* uses, as against [`pool`], which every *submission*
/// uses.
///
/// [`super::has_pending`] runs on every idle park, and a probe that started the
/// pool would spawn its workers and latch
/// [`crate::spawn_latch::mark_threads_spawned`], taking every collection
/// handle off its single-threaded path for the rest of the run.
pub(super) fn started_pool() -> Option<&'static Arc<Pool>> {
    POOL.get()
}

#[cfg(test)]
mod tests {
    use std::ptr;
    // `spawn` in a test only — threads come from `crate::os_thread` in
    // production; a test module is not in the shipped archive.
    use std::thread;

    use super::*;

    /// Every caller of the real gate reaches the same pool, and the probe door
    /// answers that pool once a submission door has started it. The racing and
    /// lock-free properties of the cell itself are pinned beside
    /// [`PublishOnce`], on a value cheap enough to build more than once.
    #[test]
    fn pool_hands_every_caller_the_same_instance() {
        let addresses: Vec<usize> = (0..4)
            .map(|_| thread::spawn(|| ptr::from_ref(pool()) as usize))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().expect("racing caller completes"))
            .collect();
        let first = addresses[0];
        assert!(
            addresses.iter().all(|a| *a == first),
            "two callers reached different offload pools"
        );
        assert_eq!(
            started_pool().map(|p| ptr::from_ref(p) as usize),
            Some(first),
            "the probe door does not see the pool the submission door started"
        );
    }
}
