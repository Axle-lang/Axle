//! The tally the `--alloc-stats` shims print on the way out of a measured
//! process: one line of totals, an optional foreign-free line, and the
//! size-band histogram.
//!
//! Entry invariant: the counters in [`crate::alloc_stats`] hold the run's
//! counts. Exit: lines on stderr through the non-allocating diagnostic path,
//! the keys spelled in `axle_common::abi::alloc_report`.

use core::fmt::{self, Display, Formatter};
use core::sync::atomic::Ordering;

use axle_common::abi::alloc_report::{self, LINE_PREFIX};

use crate::alloc_stats::{
    ALLOC_BYTES, ALLOC_CALLS, FREED_BYTES, FREE_CALLS, HISTOGRAM, REALLOC_CALLS,
};
use crate::alloc_track::FOREIGN_FREES;
use crate::{diag, profile};

/// Write the tally to stderr.
///
/// Called from `__axle_stats_exit`, which the same redirect table swaps in for
/// `__axle_exit` — so a build that did not ask to be measured never names this
/// function and the linker drops it, with the `eprintln!` formatting and the
/// panic-with-backtrace path behind it.
///
/// A measured build always answers, a zero tally included. A program whose
/// every allocation happens inside the staticlib (a `Shared<T>` block, a task's
/// argument block, a native string) makes no call the redirect can count, and
/// silence there reads as a flag that was never wired rather than as the zero
/// it is.
///
/// `key=value` throughout, the keys spelled in `axle_common::abi::alloc_report`,
/// so a bench harness can parse it without the format becoming a negotiation.
/// The histogram prints only its non-empty buckets: a line of thirty zeroes
/// says less than the six numbers that are not.
pub fn report() {
    // A profiling build redirects the allocators through these shims to
    // charge each call path, and its own report supersedes this tally. Two
    // reports of the same run, in different shapes, on the same stream is
    // noise on top of an answer.
    if profile::is_active() {
        return;
    }
    // Through libc's stderr, not `eprintln!`. The codegen redirect keeps this
    // function out of an unmeasured build's *call* graph, and the link graph is
    // a different graph: `__axle_stats_exit` names `report` whether or not
    // anything calls it, so an `std::io::stderr` here is an undefined `std`
    // symbol in every program's link.
    diag::diag_eprint(format_args!("{LINE_PREFIX}{}", Tally::read()));
    let foreign = FOREIGN_FREES.load(Ordering::Relaxed);
    if foreign > 0 {
        // Named rather than folded into `frees`: a block returned through a
        // counted shim having never been handed out by one is a fact about
        // *coverage*, not about the program's balance, and reading it as a
        // double free is exactly the mistake this counter exists to prevent.
        diag::diag_eprint(format_args!(
            "{LINE_PREFIX}{}={foreign}",
            alloc_report::FOREIGN_FREES
        ));
    }
    // Built by `Display`, not by pushing onto a `String`: the histogram line
    // travels the same non-allocating path as the one above, and a `String`
    // here would restore the link edge to the allocator that the first line
    // just left.
    diag::diag_eprint(format_args!(
        "{LINE_PREFIX}{}{}",
        alloc_report::HISTOGRAM,
        Histogram
    ));
}

/// One reading of the five counters — the report's first line.
struct Tally {
    allocs: u64,
    bytes: u64,
    frees: u64,
    reallocs: u64,
    sized_freed_bytes: u64,
}

impl Tally {
    /// The counters as they stand.
    fn read() -> Self {
        Self {
            allocs: ALLOC_CALLS.load(Ordering::Relaxed),
            bytes: ALLOC_BYTES.load(Ordering::Relaxed),
            frees: FREE_CALLS.load(Ordering::Relaxed),
            reallocs: REALLOC_CALLS.load(Ordering::Relaxed),
            sized_freed_bytes: FREED_BYTES.load(Ordering::Relaxed),
        }
    }

    /// Bytes per allocation, `0` for a run that counted none — the reporter
    /// runs on the way out of the process and must not divide by zero there.
    fn mean_bytes(&self) -> u64 {
        self.bytes.checked_div(self.allocs).unwrap_or(0)
    }
}

impl Display for Tally {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let pairs = [
            (alloc_report::ALLOCS, self.allocs),
            (alloc_report::BYTES, self.bytes),
            (alloc_report::FREES, self.frees),
            (alloc_report::REALLOCS, self.reallocs),
            (alloc_report::MEAN_BYTES, self.mean_bytes()),
            (alloc_report::SIZED_FREED_BYTES, self.sized_freed_bytes),
        ];
        for (index, (key, value)) in pairs.into_iter().enumerate() {
            if index > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{key}={value}")?;
        }
        Ok(())
    }
}

/// The non-empty buckets of [`HISTOGRAM`], rendered on demand.
///
/// A line of thirty zeroes says less than the six numbers that are not, so
/// only the occupied bands print.
struct Histogram;

impl Display for Histogram {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, slot) in HISTOGRAM.bands.iter().enumerate() {
            let n = slot.load(Ordering::Relaxed);
            if n == 0 {
                continue;
            }
            // The power of two the band starts at, not the bucket index:
            // `16=1000` says a thousand allocations of 16..31 bytes, which is a
            // fact about the program; `5=1000` is a fact about this array.
            let band_start = if i == 0 { 0u64 } else { 1u64 << (i - 1) };
            write!(f, " {}={}", band_start, n)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A measured run that counted nothing still answers, every field present
    /// and the mean a zero rather than a division by zero.
    #[test]
    fn test_tally_renders_a_zero_run_with_a_zero_mean() {
        let zero = Tally {
            allocs: 0,
            bytes: 0,
            frees: 0,
            reallocs: 0,
            sized_freed_bytes: 0,
        };
        assert_eq!(
            zero.to_string(),
            "allocs=0 bytes=0 frees=0 reallocs=0 mean_bytes=0 sized_freed_bytes=0"
        );
    }

    /// The first line's shape is the one a bench harness parses: the same keys
    /// in the same order, the mean truncated as integer division truncates.
    #[test]
    fn test_tally_renders_every_key_in_order() {
        let tally = Tally {
            allocs: 3,
            bytes: 32,
            frees: 2,
            reallocs: 1,
            sized_freed_bytes: 16,
        };
        assert_eq!(
            tally.to_string(),
            "allocs=3 bytes=32 frees=2 reallocs=1 mean_bytes=10 sized_freed_bytes=16"
        );
    }
}
