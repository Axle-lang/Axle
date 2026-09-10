//! The first-call gate in front of the process-wide pool.
//!
//! Entry: [`pool`] starts the pool if nothing has, [`started_pool`] answers
//! only if something already did. Exit: however many callers race, exactly one
//! pool exists and every one of them is handed it.
//!
//! The two doors are the module's whole point. Starting the pool spawns OS
//! threads and latches the process's multi-threaded flag, so which callers may
//! trigger that is a design decision and not an implementation detail — see
//! [`started`].

use std::sync::Arc;

use super::pool::{Pool, OFFLOAD_POOL_SIZE};
use crate::sync::Mutex;

/// The process-wide pool, started on the first offload and never torn down.
///
/// Genuinely lazy, unlike the const-initialised registries elsewhere in this
/// crate: starting it spawns [`OFFLOAD_POOL_SIZE`] OS threads, which a program
/// that never offloads must not pay for. So it needs a first-call gate, and a
/// `OnceLock` is the wrong one — it names
/// `std::sys::sync::once::futex::Once::call`, an undefined symbol in the object
/// holding this crate's `extern "C"` entry points, which the linker follows
/// into `std` in every program (`.claude/roadmap/perf.md` §6.9).
/// [`crate::sync::Mutex`] is const-constructible and needs no gate of its own.
///
/// [`start_once`] holds the lock **across** `Pool::start`, which is what makes
/// two racing callers start one pool instead of two — a loser that discarded
/// its own would leave four workers parked on a queue nobody can reach.
static POOL: Mutex<Option<&'static Arc<Pool>>> = Mutex::new(None);

/// Build `slot`'s value on the first call and hand the same one back ever
/// after.
///
/// The lock spans `build`, which is the whole point: released before it, two
/// racing callers would each construct a value and each return its own, and
/// the one that lost the write would still be running.
///
/// Generic over what is built so a test can race it on something cheap — a
/// gate whose only exercise is the real pool cannot be shown to hold, because
/// by the time any test looks the pool is already started.
fn start_once<T: 'static>(
    slot: &Mutex<Option<&'static T>>,
    build: impl FnOnce() -> T,
) -> &'static T {
    let mut held = slot.lock();
    if let Some(started) = *held {
        return started;
    }
    // Leaked on purpose: what this gate builds outlives every caller.
    let started: &'static T = Box::leak(Box::new(build()));
    *held = Some(started);
    started
}

/// What [`start_once`] built, or `None` while nothing has yet — a peek that
/// never builds.
///
/// The distinction is load-bearing rather than a convenience: [`has_pending`]
/// runs on every idle park, including in a program that never offloads, and a
/// probe that reached [`start_once`] would be what starts the pool. That costs
/// four OS threads and latches [`crate::thread::mark_threads_spawned`], which
/// takes every collection handle in the process off its single-threaded path
/// for the rest of the run.
fn started<T: 'static>(slot: &Mutex<Option<&'static T>>) -> Option<&'static T> {
    *slot.lock()
}

pub(super) fn pool() -> &'static Arc<Pool> {
    // The join handles are dropped, as `Pool::request_shutdown`'s contract
    // says — nothing ever joins the process-wide pool's workers.
    start_once(&POOL, || Pool::start(OFFLOAD_POOL_SIZE).0)
}

/// `true` once some offload has started the process-wide pool. Exposed for
/// the laziness guard under `tests/`, which needs its own process to observe
/// the un-started state.
#[doc(hidden)]
pub fn pool_is_started() -> bool {
    started(&POOL).is_some()
}

/// The pool if some offload already started it, and `None` otherwise — the
/// door every *probe* uses, as against [`pool`], which every *submission*
/// uses. See [`started`] for why the two are separate.
pub(super) fn started_pool() -> Option<&'static Arc<Pool>> {
    started(&POOL)
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    // `sleep` only — threads come from `crate::os_thread` in production; a
    // test module is not in the shipped archive.
    use std::thread;

    /// The first-use gate builds exactly one value however many callers race
    /// for it, and every one of them gets that value.
    ///
    /// Raced on a cheap probe rather than on `pool()`: the process-wide pool
    /// is already started by the time any test runs, so racing it would
    /// exercise the "already built" arm and prove nothing about the gate.
    /// Two pools instead of one is not a crash — it is four workers parked on
    /// a queue nobody can reach — so a test is the only thing that sees it.
    #[test]
    fn start_once_builds_one_value_for_racing_callers() {
        static PROBE: Mutex<Option<&'static u32>> = Mutex::new(None);
        static BUILDS: AtomicUsize = AtomicUsize::new(0);

        let addresses: Vec<usize> = (0..8)
            .map(|_| {
                thread::spawn(|| {
                    let built = start_once(&PROBE, || {
                        BUILDS.fetch_add(1, Ordering::Relaxed);
                        // Wide enough that a gate releasing its lock before
                        // the build lets a second caller in.
                        thread::sleep(Duration::from_millis(20));
                        7u32
                    });
                    ptr::from_ref(built) as usize
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().expect("racing caller completes"))
            .collect();

        assert_eq!(
            BUILDS.load(Ordering::Relaxed),
            1,
            "the gate built more than one value"
        );
        let first = addresses[0];
        assert!(
            addresses.iter().all(|a| *a == first),
            "racing callers were handed different values"
        );
    }

    /// Every caller of the real gate reaches the same pool — the same
    /// property, read off the singleton production uses.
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
    }
}
