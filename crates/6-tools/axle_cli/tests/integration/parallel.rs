//! Bounded parallel fan-out for the sample harnesses.
//!
//! The sample tests fan compile / run / analyse work out across worker
//! threads. This is sound because the compile+link pipeline is
//! concurrency-safe by construction (see
//! [`crate::support::compile_sample_to_exe`]), the analysis entrypoints
//! are pure, and `live_log` serialises its writes.
//!
//! A permit bounds a **heavy thread**, and an item is charged for one either by
//! the fan-out or by the work itself — never by both, which is why there are two
//! entry points rather than one.
//!
//! A pure-analysis item — `run_check_pipeline`, `analyze_capturing` — starts no
//! thread of its own, so [`parallel_map`] charges it one before running it.
//!
//! A compile or a run does start its own, and takes the permits where they
//! start: [`compile_sample_to_exe_with`](crate::support::compile_sample_to_exe_with)
//! holds one per LLVM context a build runs at once, and
//! [`run_under_watchdog`](crate::run::run_under_watchdog) holds one for the
//! child. [`parallel_map_self_bounded`] is for those, and the separation is
//! load-bearing rather than tidy: an item holding one permit at the fan-out
//! while asking for four more needs a pool that still has five, and every other
//! wide item waiting the same way is a pool that deadlocks. Charging the work
//! where it happens is also what makes the charge honest: a four-unit build
//! holds four permits for exactly as long as it runs four contexts, where a
//! charge taken at the fan-out is held for the whole item — through the
//! single-unit build, the split build and both runs — while one thread at a
//! time is what is running.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::{env, thread};

/// Number of worker threads for the sample fan-out. Defaults to the
/// host's core count so the suite scales with the machine; the
/// `AXLE_TEST_THREADS` env var pins a fixed count (set `1` to debug a
/// flaky sample sequentially).
pub(crate) fn worker_count() -> usize {
    env::var("AXLE_TEST_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .or_else(|| thread::available_parallelism().ok().map(|n| n.get()))
        .unwrap_or(4)
        .max(1)
}

/// Process-wide permit pool bounding how many heavy work units run at
/// once across *all* sample tests. `cargo test` runs the test functions
/// concurrently, so without a shared ceiling the host would see
/// `tests × worker_count()` simultaneous compiles oversubscribing the
/// cores. Sized to `worker_count()` once, on first use.
struct Permits {
    available: Mutex<usize>,
    ready: Condvar,
}

static PERMITS: OnceLock<Permits> = OnceLock::new();

fn permits() -> &'static Permits {
    PERMITS.get_or_init(|| Permits {
        available: Mutex::new(worker_count()),
        ready: Condvar::new(),
    })
}

/// RAII permit: blocks on construction until enough slots free, hands them
/// back on drop (even on a worker panic, via unwinding).
///
/// A permit is **one heavy thread**, not one work item, and the two stopped
/// being the same thing when a compile became able to split itself: a build at
/// `--codegen-units N` runs `N` LLVM contexts at once, each with its own merged
/// stdlib module. One permit for the whole call would let the pool believe it
/// was holding the core count while it was holding `N` times it — and the
/// machine that minds says so through an `lld` that dies, not an assertion.
///
/// A holder never asks for a second permit, so the wait-for graph has no cycle
/// and the pool cannot deadlock.
pub(crate) struct PermitGuard {
    held: usize,
}

impl PermitGuard {
    /// Take `weight` permits at once, for a unit of work that will itself run
    /// `weight` heavy threads.
    ///
    /// All of them or none: a partial take that then waited for the rest could
    /// hold permits two waiters each need. Clamped to the pool's whole size,
    /// because a request above it could never be satisfied — a pool that
    /// deadlocks is worse than one that occasionally lets a single wide unit
    /// run on its own, which is what a requested width above the core count
    /// means either way.
    pub(crate) fn weighted(weight: usize) -> Self {
        let want = weight.clamp(1, worker_count());
        let p = permits();
        let mut avail = p.available.lock().unwrap_or_else(|e| e.into_inner());
        while *avail < want {
            avail = p.ready.wait(avail).unwrap_or_else(|e| e.into_inner());
        }
        *avail -= want;
        PermitGuard { held: want }
    }
}

impl Drop for PermitGuard {
    fn drop(&mut self) {
        let p = permits();
        let mut avail = p.available.lock().unwrap_or_else(|e| e.into_inner());
        *avail += self.held;
        // Every waiter, not one: a single notify can wake a waiter whose
        // `want` is still unmet while another it would have satisfied stays
        // parked, and the pool then idles with permits in hand.
        p.ready.notify_all();
    }
}

/// Who takes the permit for one item.
///
/// `Copy` because every worker captures it: a `move` closure would take it from
/// the first thread and leave the others unable to name it.
#[derive(Clone, Copy)]
enum PermitTaken {
    /// The item's work starts no heavy thread of its own, so the fan-out holds
    /// one for the duration of the call.
    ByTheFanOut,
    /// The item's work takes its own, where it starts its threads. The fan-out
    /// holds none: holding one while the item asks for several is a pool that
    /// deadlocks.
    ByTheWork,
}

/// Run `f` over every item across `worker_count()` threads, work-
/// stealing through a shared atomic cursor, and return the results in
/// input order (so the per-sample log stays deterministic regardless of
/// completion order), each item holding one permit for its duration.
pub(crate) fn parallel_map<T, R>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    fan_out(items, PermitTaken::ByTheFanOut, f)
}

/// [`parallel_map`] for items whose work takes its own permits — a compile, a
/// run — rather than being charged one by the fan-out. See the module header.
pub(crate) fn parallel_map_self_bounded<T, R>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    fan_out(items, PermitTaken::ByTheWork, f)
}

fn fan_out<T, R>(items: &[T], permits: PermitTaken, f: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    let n = items.len();
    let workers = worker_count().min(n.max(1));
    let cursor = AtomicUsize::new(0);
    let cursor_ref = &cursor;
    let f_ref = &f;

    let mut indexed: Vec<(usize, R)> = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(move || {
                let mut local: Vec<(usize, R)> = Vec::new();
                loop {
                    let i = cursor_ref.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let _permit = match permits {
                        PermitTaken::ByTheFanOut => Some(PermitGuard::weighted(1)),
                        PermitTaken::ByTheWork => None,
                    };
                    local.push((i, f_ref(&items[i])));
                }
                local
            }));
        }
        let mut combined: Vec<(usize, R)> = Vec::new();
        for h in handles {
            combined.extend(h.join().expect("integration worker thread panicked"));
        }
        combined
    });

    indexed.sort_by_key(|(i, _)| *i);
    indexed.into_iter().map(|(_, r)| r).collect()
}
