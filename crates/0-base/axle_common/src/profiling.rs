//! Cross-cutting pass profiler — collects per-pass wall-clock time and
//! process RSS so `axle build --verbose` can attribute compile cost to
//! individual sema / codegen passes.
//!
//! Pure data + timing live here (L1). The memory probe (an OS call)
//! and the rendering (stderr I/O) live in the L4 driver `axle_cli`,
//! injected via a function pointer so this crate stays free of OS
//! calls — a sema pass recording into a caller-owned `Profiler` does
//! no I/O of its own, only a clock read and an injected probe call.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

/// One recorded pass: its name, nesting depth (for the rendered tree),
/// wall-clock duration, and the process RSS measured just after it ran
/// together with the delta vs just before. The `rss_*` fields are `0`
/// when no memory probe is wired.
#[derive(Debug, Clone)]
pub struct PassSample {
    /// Entry order. Stamped when the pass *starts*, so sorting by it
    /// yields a pre-order tree (a parent before its children), even
    /// though the sample itself is recorded on completion.
    pub start_seq: u64,
    /// Pass name as shown to the user — a top phase (`lex`, `sema`,
    /// `codegen`) at depth 0, a sub-pass (`const_fold`, `licm`, …)
    /// below.
    pub name: &'static str,
    /// Indentation level in the rendered report (0 = top phase).
    pub depth: u8,
    /// Wall-clock time the pass took.
    pub dur: Duration,
    /// Process RSS (bytes) sampled right after the pass; `0` if no
    /// probe is wired.
    pub rss_after: u64,
    /// `rss_after - rss_before` (bytes); the pass's own working-set
    /// growth. Can be negative when a pass frees more than it allocates.
    pub rss_delta: i64,
}

/// Collects [`PassSample`]s. Shared by `&` (interior mutability) so it
/// threads through deeply-nested pass drivers without `&mut` plumbing.
/// A disabled profiler records nothing and skips the clock / probe
/// calls entirely, so leaving it wired on the hot path is free.
pub struct Profiler {
    enabled: bool,
    mem_probe: Option<fn() -> u64>,
    samples: RefCell<Vec<PassSample>>,
    next_seq: Cell<u64>,
}

impl Profiler {
    /// A no-op profiler: [`Profiler::time`] runs the body and records
    /// nothing.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            mem_probe: None,
            samples: RefCell::new(Vec::new()),
            next_seq: Cell::new(0),
        }
    }

    /// An active profiler. `mem_probe` returns the current process RSS
    /// in bytes (injected by the driver so L1 stays OS-agnostic); pass
    /// `None` to record timings only.
    pub fn new(mem_probe: Option<fn() -> u64>) -> Self {
        Self {
            enabled: true,
            mem_probe,
            samples: RefCell::new(Vec::new()),
            next_seq: Cell::new(0),
        }
    }

    /// Time `f`, recording a [`PassSample`] when enabled. Returns `f`'s
    /// value untouched so call sites wrap transparently.
    pub fn time<R>(&self, name: &'static str, depth: u8, f: impl FnOnce() -> R) -> R {
        if !self.enabled {
            return f();
        }
        // Stamp the entry order before running `f` so a parent sorts
        // ahead of the children it spawns inside `f`.
        let start_seq = self.next_seq.get();
        self.next_seq.set(start_seq + 1);
        let rss_before = self.mem_probe.map_or(0, |p| p());
        let start = Instant::now();
        let out = f();
        let dur = start.elapsed();
        let rss_after = self.mem_probe.map_or(0, |p| p());
        self.samples.borrow_mut().push(PassSample {
            start_seq,
            name,
            depth,
            dur,
            rss_after,
            rss_delta: rss_after as i64 - rss_before as i64,
        });
        out
    }

    /// Record a duration a caller measured itself.
    ///
    /// [`Profiler::time`] covers a phase that runs as one contiguous
    /// block. A phase that is *interleaved* — the workspace driver lexes
    /// and parses each crate in turn, so `lex` and `parse` alternate N
    /// times — has no such block to wrap: timing each visit yields N
    /// rows of the same name, and wrapping the loop fuses two phases
    /// into one number. The caller accumulates instead and files one row
    /// per phase, which is the shape the single-source driver reports.
    ///
    /// The RSS columns read `0` (rendered `—`): a delta across
    /// non-contiguous intervals would not describe any one phase.
    pub fn record(&self, name: &'static str, depth: u8, dur: Duration) {
        if !self.enabled {
            return;
        }
        let start_seq = self.next_seq.get();
        self.next_seq.set(start_seq + 1);
        self.samples.borrow_mut().push(PassSample {
            start_seq,
            name,
            depth,
            dur,
            rss_after: 0,
            rss_delta: 0,
        });
    }

    /// The recorded samples in execution order.
    pub fn samples(&self) -> Vec<PassSample> {
        self.samples.borrow().clone()
    }
}

/// Time `f` through `prof` when present, else just run it. Lets pass
/// drivers thread `Option<&Profiler>` without an `if`-ladder at every
/// call site.
pub fn timed<R>(
    prof: Option<&Profiler>,
    name: &'static str,
    depth: u8,
    f: impl FnOnce() -> R,
) -> R {
    match prof {
        Some(p) => p.time(name, depth, f),
        None => f(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_disabled_profiler_runs_the_body_and_records_nothing() {
        let prof = Profiler::disabled();
        let out = prof.time("pass", 0, || 41 + 1);
        assert_eq!(out, 42);
        assert!(prof.samples().is_empty());
    }

    #[test]
    fn test_timed_without_a_profiler_runs_the_body() {
        let out = timed(None, "pass", 0, || "ran");
        assert_eq!(out, "ran");
    }

    #[test]
    fn test_time_returns_the_body_value_and_records_one_sample() {
        let prof = Profiler::new(None);
        let out = timed(Some(&prof), "pass", 1, || 7);
        assert_eq!(out, 7);
        let samples = prof.samples();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].name, "pass");
        assert_eq!(samples[0].depth, 1);
        assert_eq!(samples[0].rss_after, 0, "no probe wired: rss stays 0");
        assert_eq!(samples[0].rss_delta, 0);
    }

    #[test]
    fn test_record_files_the_caller_measured_duration_as_one_sample() {
        let prof = Profiler::new(None);
        prof.record("lex", 0, Duration::from_millis(3));
        let samples = prof.samples();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].name, "lex");
        assert_eq!(samples[0].depth, 0);
        assert_eq!(samples[0].dur, Duration::from_millis(3));
        assert_eq!(samples[0].rss_after, 0, "no interval to sample RSS over");
    }

    #[test]
    fn test_record_on_a_disabled_profiler_records_nothing() {
        let prof = Profiler::disabled();
        prof.record("lex", 0, Duration::from_millis(3));
        assert!(prof.samples().is_empty());
    }

    #[test]
    fn test_record_and_time_share_one_entry_order() {
        // An accumulated phase filed with `record` must sort among the
        // timed phases by when it was filed, or the renderer draws it
        // outside the tree it belongs to.
        let prof = Profiler::new(None);
        prof.record("lex", 0, Duration::from_millis(1));
        prof.time("sema", 0, || {});
        let mut samples = prof.samples();
        samples.sort_by_key(|s| s.start_seq);
        assert_eq!(
            samples.iter().map(|s| s.name).collect::<Vec<_>>(),
            ["lex", "sema"]
        );
    }

    #[test]
    fn test_nested_time_stamps_the_parent_before_its_children() {
        // Samples are pushed on completion (children first), but
        // `start_seq` is stamped on entry, so sorting by it yields the
        // pre-order tree the renderer relies on.
        let prof = Profiler::new(None);
        prof.time("parent", 0, || {
            prof.time("child_a", 1, || {});
            prof.time("child_b", 1, || {});
        });
        let samples = prof.samples();
        let seq_of = |name: &str| {
            samples
                .iter()
                .find(|s| s.name == name)
                .expect("every timed pass records a sample")
                .start_seq
        };
        assert!(seq_of("parent") < seq_of("child_a"));
        assert!(seq_of("child_a") < seq_of("child_b"));
    }

    #[test]
    fn test_rss_delta_goes_negative_when_the_probe_reports_a_shrink() {
        use std::sync::atomic::{AtomicU64, Ordering};
        // The probe is a bare `fn` pointer, so the shrinking sequence
        // rides a static: the probe reports a shrink across the pass.
        static NEXT_RSS: AtomicU64 = AtomicU64::new(100);
        fn shrinking_probe() -> u64 {
            NEXT_RSS.swap(40, Ordering::SeqCst)
        }
        let prof = Profiler::new(Some(shrinking_probe));
        prof.time("pass", 0, || {});
        let samples = prof.samples();
        assert_eq!(samples[0].rss_after, 40);
        assert_eq!(samples[0].rss_delta, -60);
    }
}
