//! Allocation counters — what the program actually asked the allocator for.
//!
//! # Why they exist
//!
//! Every memory decision the compiler makes is visible statically: a tier is
//! stamped on the HIR, an allocator symbol is resolved from a table. None of
//! that says how many times a site *ran*. A loop that allocates three objects
//! per iteration and a loop that allocates three objects once are the same
//! three stamped sites, and only one of them is worth a pass.
//!
//! # How they are reached
//!
//! These shims are never called by an ordinary build. `axle build
//! --alloc-stats` redirects the module's allocator declarations onto them
//! (`axle_codegen`'s `compiler::alloc_stats::redirect_allocators`, whose
//! `ALLOC_STATS_REDIRECTS` table is where the pairing with these names lives),
//! which is what makes the counting free when it is off: the emitted code calls
//! `malloc` exactly as before, and the linker drops everything here. Because
//! the redirect covers the *linked* module, the count includes stdlib and
//! runtime allocations, not only the user's.
//!
//! The corollary is that a non-zero counter means the redirect happened, so
//! [`report`] needs no flag of its own: it prints when there is something to
//! print and is silent otherwise.
//!
//! # What a counter is worth
//!
//! Counts, byte totals and the size histogram are exact. They are *not* a
//! timing measurement: the shim adds a call and two atomics per allocation, so
//! wall-clock belongs to a build with the flag off. Reading a stats run's
//! duration as the program's duration is the one misuse this module invites.

use core::fmt::{self, Display, Formatter};
use std::sync::atomic::{AtomicU64, Ordering};

use libc::c_void;

use crate::alloc_track::{track_alloc, track_free, FOREIGN_FREES};
use crate::{diag, memory, profile, string_cache};

/// One bucket per power of two, `[2^i, 2^(i+1))`, plus bucket 0 for a
/// zero-byte request. Sizes at or above `2^(BUCKETS-1)` land in the last
/// bucket — a single "huge" tail is enough, since the interesting question
/// there is *whether* such an allocation happened, not its exact width.
const BUCKETS: usize = 32;

/// Calls to an allocating shim (`malloc` / `calloc` / `realloc`).
static ALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
/// Bytes those calls asked for, before any allocator rounding.
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
/// Calls to the freeing shim, null pointers included (a `free(NULL)` is a real
/// call the program made, and the gap between frees and allocs is the reading
/// this counter exists for).
static FREE_CALLS: AtomicU64 = AtomicU64::new(0);
/// Calls that went through `realloc` — counted apart because a growth that
/// extends in place is the one allocation shape that costs no new block.
static REALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
/// Bytes returned through the one deallocator that is told a size
/// (`__axle_runtime_huge_free`). Deliberately partial: `free` is handed a
/// pointer alone, and recovering its size would need a side table this must not
/// carry. Read as a floor on what came back, never as the complement of
/// [`ALLOC_BYTES`].
static FREED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Requested-size histogram. A flat array of atomics rather than a lock: the
/// shim sits in front of `malloc`, so it must not be able to block.
#[allow(clippy::declare_interior_mutable_const)]
const ZERO: AtomicU64 = AtomicU64::new(0);
static HISTOGRAM: [AtomicU64; BUCKETS] = [ZERO; BUCKETS];

/// The bucket a request of `size` bytes belongs to.
fn bucket(size: u64) -> usize {
    if size == 0 {
        return 0;
    }
    // `64 - leading_zeros` is the index of the highest set bit + 1, i.e. the
    // power-of-two band the size sits in.
    let band = (u64::BITS - size.leading_zeros()) as usize;
    band.min(BUCKETS - 1)
}

/// Record one allocation of `size` bytes.
fn note_alloc(size: u64) {
    ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
    HISTOGRAM[bucket(size)].fetch_add(1, Ordering::Relaxed);
}

/// Counting stand-in for `malloc`.
///
/// # Safety
///
/// Forwards its argument to `libc::malloc` unchanged; the caller's obligations
/// are `malloc`'s own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_malloc(size: usize) -> *mut c_void {
    note_alloc(size as u64);
    let p = libc::malloc(size);
    track_alloc(p, size as u64);
    p
}

/// Counting stand-in for `calloc`.
///
/// # Safety
///
/// Forwards to `libc::calloc` unchanged; the caller's obligations are
/// `calloc`'s own. The recorded size saturates rather than wrapping, so a
/// product that would overflow is reported as large instead of as small.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_calloc(nmemb: usize, size: usize) -> *mut c_void {
    let bytes = (nmemb as u64).saturating_mul(size as u64);
    note_alloc(bytes);
    let p = libc::calloc(nmemb, size);
    track_alloc(p, bytes);
    p
}

/// Counting stand-in for `realloc`.
///
/// # Safety
///
/// Forwards to `libc::realloc` unchanged; the caller's obligations are
/// `realloc`'s own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    note_alloc(size as u64);
    // Two movements, not one: the old block goes back and a new one comes
    // out. Recorded in that order, and the old address is *not* reported as a
    // double free when the allocator hands the same one back — the fresh
    // `track_alloc` overwrites its tombstone.
    track_free(ptr);
    let p = libc::realloc(ptr, size);
    track_alloc(p, size as u64);
    p
}

/// Counting stand-in for `free`.
///
/// # Safety
///
/// Forwards to `libc::free` unchanged; the caller's obligations are `free`'s
/// own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_free(ptr: *mut c_void) {
    FREE_CALLS.fetch_add(1, Ordering::Relaxed);
    track_free(ptr);
    libc::free(ptr);
}

/// Counting stand-in for `__axle_runtime_huge_alloc`.
///
/// The huge tier needs its own pair: it is a *runtime* function, so the
/// `libc::malloc` it performs happens inside the staticlib where a module-level
/// redirect cannot reach it.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the huge allocator's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_huge_alloc(size: usize) -> *mut c_void {
    note_alloc(size as u64);
    let p = memory::__axle_runtime_huge_alloc(size);
    track_alloc(p, size as u64);
    p
}

/// Counting stand-in for `__axle_runtime_huge_calloc`.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the huge allocator's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_huge_calloc(nmemb: usize, size: usize) -> *mut c_void {
    let bytes = (nmemb as u64).saturating_mul(size as u64);
    note_alloc(bytes);
    let p = memory::__axle_runtime_huge_calloc(nmemb, size);
    track_alloc(p, bytes);
    p
}

/// Counting stand-in for `__axle_runtime_huge_free`.
///
/// The one deallocator handed a byte count, which makes it the only place these
/// counters can say how much memory came *back*. Everything else can be asked
/// how much went out.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the huge deallocator's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_huge_free(ptr: *mut c_void, size: usize) {
    FREE_CALLS.fetch_add(1, Ordering::Relaxed);
    FREED_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    track_free(ptr);
    memory::__axle_runtime_huge_free(ptr, size)
}

/// Counting stand-in for the string-buffer recycler's allocation.
///
/// The recycler is where a string buffer is actually taken from, so leaving it
/// uncounted made a program that allocates three million of them report thirty.
/// Routing an allocation somewhere new does not make it stop happening, and a
/// counter that says otherwise is worse than no counter.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the pool's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_string_pool_alloc(total: usize) -> *mut c_void {
    note_alloc(total as u64);
    // SAFETY: forwarded verbatim.
    unsafe { string_cache::axle_string_pool_alloc(total) as *mut c_void }
}

/// Counting stand-in for the string-buffer recycler's release. Sized, like the
/// huge tier's, so the bytes that came back are counted with it.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the pool's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_string_pool_free(base: *mut c_void, total: usize) {
    FREE_CALLS.fetch_add(1, Ordering::Relaxed);
    FREED_BYTES.fetch_add(total as u64, Ordering::Relaxed);
    // SAFETY: forwarded verbatim.
    unsafe { string_cache::axle_string_pool_free(base as *mut u8, total) }
}

/// Write the tally to stderr, or nothing at all when no shim ever ran.
///
/// Called from `__axle_stats_exit`, which the same redirect table swaps in for
/// `__axle_exit` — so a build that did not ask to be measured never names this
/// function and the linker drops it, with the `eprintln!` formatting and the
/// panic-with-backtrace path behind it.
///
/// The `calls == 0` early return stays, and is a different guarantee: it is
/// what makes a *measured* build print nothing when the redirect reached no
/// allocator. It is not what keeps the cost off an unmeasured one — a runtime
/// guard cannot, which is why the decision moved to codegen.
///
/// Two lines, `key=value` throughout, so a bench harness can parse it without
/// the format becoming a negotiation. The histogram prints only its non-empty
/// buckets: a line of thirty zeroes says less than the six numbers that are
/// not.
pub fn report() {
    // A profiling build redirects the allocators through these shims to
    // charge each call path, and its own report supersedes this tally. Two
    // reports of the same run, in different shapes, on the same stream is
    // noise on top of an answer.
    if profile::is_active() {
        return;
    }
    let calls = ALLOC_CALLS.load(Ordering::Relaxed);
    if calls == 0 {
        return;
    }
    let bytes = ALLOC_BYTES.load(Ordering::Relaxed);
    // Through libc's stderr, not `eprintln!`. The codegen redirect keeps this
    // function out of an unmeasured build's *call* graph, and the link graph is
    // a different graph: `__axle_stats_exit` names `report` whether or not
    // anything calls it, so an `std::io::stderr` here is an undefined `std`
    // symbol in every program's link.
    diag::diag_eprint(format_args!(
        "axle-alloc-stats: allocs={} bytes={} frees={} reallocs={} mean_bytes={} \
         sized_freed_bytes={}",
        calls,
        bytes,
        FREE_CALLS.load(Ordering::Relaxed),
        REALLOC_CALLS.load(Ordering::Relaxed),
        bytes / calls,
        FREED_BYTES.load(Ordering::Relaxed),
    ));
    let foreign = FOREIGN_FREES.load(Ordering::Relaxed);
    if foreign > 0 {
        // Named rather than folded into `frees`: a block returned through a
        // counted shim having never been handed out by one is a fact about
        // *coverage*, not about the program's balance, and reading it as a
        // double free is exactly the mistake this counter exists to prevent.
        diag::diag_eprint(format_args!("axle-alloc-stats: foreign_frees={foreign}"));
    }
    // Built by `Display`, not by pushing onto a `String`: the histogram line
    // travels the same non-allocating path as the one above, and a `String`
    // here would restore the link edge to the allocator that the first line
    // just left.
    diag::diag_eprint(format_args!("axle-alloc-stats: hist{}", Histogram));
}

/// The non-empty buckets of [`HISTOGRAM`], rendered on demand.
///
/// A line of thirty zeroes says less than the six numbers that are not, so
/// only the occupied bands print.
struct Histogram;

impl Display for Histogram {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, slot) in HISTOGRAM.iter().enumerate() {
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

    /// The banding, at the two edges that decide every other bucket: a size is
    /// counted under the power of two it reaches, not the one it fits in.
    #[test]
    fn test_bucket_bands_by_highest_set_bit() {
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(1), 1);
        assert_eq!(bucket(2), 2);
        assert_eq!(bucket(3), 2);
        assert_eq!(bucket(4), 3);
        assert_eq!(bucket(255), 8);
        assert_eq!(bucket(256), 9);
    }

    /// A size past the last band saturates instead of indexing out of the
    /// array — the shim runs in front of `malloc` and must not panic there.
    #[test]
    fn test_bucket_saturates_at_the_last_band() {
        assert_eq!(bucket(u64::MAX), BUCKETS - 1);
        assert_eq!(bucket(1 << 40), BUCKETS - 1);
    }

    /// Silence is the contract for an ordinary build: the shims are linked into
    /// every program and must announce nothing when none of them ran.
    #[test]
    fn test_report_is_silent_when_nothing_was_counted() {
        assert_eq!(
            ALLOC_CALLS.load(Ordering::Relaxed),
            0,
            "another test in this binary counted an allocation; the silence \
             contract can only be observed on a fresh counter"
        );
        report();
    }
}
