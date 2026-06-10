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

/// One recorded pass: its group, name, nesting depth (for the rendered
/// tree), wall-clock duration, and the process RSS measured just after
/// it ran together with the delta vs just before. The `rss_*` fields
/// are `0` when no memory probe is wired.
#[derive(Debug, Clone)]
pub struct PassSample {
    /// Entry order. Stamped when the pass *starts*, so sorting by it
    /// yields a pre-order tree (a parent group before its children),
    /// even though the sample itself is recorded on completion.
    pub start_seq: u64,
    /// Coarse phase the pass belongs to (`lex`, `parse`, `sema`,
    /// `codegen`, `link`).
    pub group: &'static str,
    /// Pass name as shown to the user (`const_fold`, `licm`, …).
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

    /// `true` when samples are being recorded.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Time `f`, recording a [`PassSample`] when enabled. Returns `f`'s
    /// value untouched so call sites wrap transparently.
    pub fn time<R>(
        &self,
        group: &'static str,
        name: &'static str,
        depth: u8,
        f: impl FnOnce() -> R,
    ) -> R {
        if !self.enabled {
            return f();
        }
        // Stamp the entry order before running `f` so a parent group
        // sorts ahead of the children it spawns inside `f`.
        let start_seq = self.next_seq.get();
        self.next_seq.set(start_seq + 1);
        let rss_before = self.mem_probe.map_or(0, |p| p());
        let start = Instant::now();
        let out = f();
        let dur = start.elapsed();
        let rss_after = self.mem_probe.map_or(0, |p| p());
        self.samples.borrow_mut().push(PassSample {
            start_seq,
            group,
            name,
            depth,
            dur,
            rss_after,
            rss_delta: rss_after as i64 - rss_before as i64,
        });
        out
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
    group: &'static str,
    name: &'static str,
    depth: u8,
    f: impl FnOnce() -> R,
) -> R {
    match prof {
        Some(p) => p.time(group, name, depth, f),
        None => f(),
    }
}
