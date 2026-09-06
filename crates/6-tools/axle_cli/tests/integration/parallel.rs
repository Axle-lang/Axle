//! Bounded parallel fan-out for the sample harnesses.
//!
//! The sample tests fan compile / run / analyse work out across worker
//! threads. This is sound because the compile+link pipeline is
//! concurrency-safe by construction (see
//! [`crate::support::compile_sample_to_exe`]), the analysis entrypoints
//! are pure, and `live_log` serialises its writes. A process-wide permit
//! pool keeps total heavy concurrency bounded to the core count even
//! while `cargo test` runs the sample test functions in parallel.
//!
//! A permit is one **heavy thread**, which is not the same as one work item:
//! a build at `--codegen-units N` runs `N` LLVM contexts at once, so it takes
//! `N` permits ([`parallel_map_weighted`]) rather than leaving the ceiling a
//! number the pool no longer holds.

/// Number of worker threads for the sample fan-out. Defaults to the
/// host's core count so the suite scales with the machine; the
/// `AXLE_TEST_THREADS` env var pins a fixed count (set `1` to debug a
/// flaky sample sequentially).
pub(crate) fn worker_count() -> usize {
    std::env::var("AXLE_TEST_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .or_else(|| std::thread::available_parallelism().ok().map(|n| n.get()))
        .unwrap_or(4)
        .max(1)
}

/// Process-wide permit pool bounding how many heavy work units run at
/// once across *all* sample tests. `cargo test` runs the test functions
/// concurrently, so without a shared ceiling the host would see
/// `tests × worker_count()` simultaneous compiles oversubscribing the
/// cores. Sized to `worker_count()` once, on first use.
struct Permits {
    available: std::sync::Mutex<usize>,
    ready: std::sync::Condvar,
}

static PERMITS: std::sync::OnceLock<Permits> = std::sync::OnceLock::new();

fn permits() -> &'static Permits {
    PERMITS.get_or_init(|| Permits {
        available: std::sync::Mutex::new(worker_count()),
        ready: std::sync::Condvar::new(),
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
struct PermitGuard {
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
    /// run on its own.
    fn weighted(weight: usize) -> Self {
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

/// Run `f` over every item across `worker_count()` threads, work-
/// stealing through a shared atomic cursor, and return the results in
/// input order (so the per-sample log stays deterministic regardless of
/// completion order). Each `f` invocation holds a global [`PermitGuard`]
/// so total heavy concurrency across the whole test binary stays bounded
/// to the core count.
pub(crate) fn parallel_map<T, R>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    parallel_map_weighted(items, 1, f)
}

/// [`parallel_map`] where one item is worth `weight` permits — the count of
/// heavy threads a single `f` will run, not the count of items.
pub(crate) fn parallel_map_weighted<T, R>(
    items: &[T],
    weight: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    let n = items.len();
    let workers = worker_count().min(n.max(1));
    let cursor = std::sync::atomic::AtomicUsize::new(0);
    let cursor_ref = &cursor;
    let f_ref = &f;

    let mut indexed: Vec<(usize, R)> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(move || {
                let mut local: Vec<(usize, R)> = Vec::new();
                loop {
                    let i = cursor_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let _permit = PermitGuard::weighted(weight);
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
