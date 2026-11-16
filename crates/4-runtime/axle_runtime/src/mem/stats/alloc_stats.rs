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
//! the redirect covers the *linked* module, the count includes the stdlib and
//! runtime bodies folded into it, not only the user's.
//!
//! What it cannot reach is an allocation Rust code makes *inside* the
//! staticlib, where the module holds no call to rename: a `Shared<T>` block
//! (the shared cache), a spawn's argument block and a coroutine frame (the
//! frame pool), a task's stack, a native's own `Vec` or `String`. Those are
//! not counted, and a program made only of them reports a zero tally.
//!
//! A string buffer the runtime builds itself (a concatenation, a `toString`, a
//! native's result) is in that set too, and so is its release: a string release
//! is counted only for a buffer a counting shim handed out, so the two ends of
//! one block are always counted by the same mechanism or not at all.
//!
//! One limit remains: a counted string released by a runtime path that bypasses
//! the counted string door (the exception free and payload release, thread
//! teardown, `printf`, the marshalling helpers) leaves its base in the
//! membership set. If the recycler then reissues that base to a string the
//! runtime builds itself, that string's later counted release is counted as a
//! free with no allocation behind it. The tally can read one release too many
//! for such a program; the door itself ([`__axle_stats_string_free`],
//! [`__axle_stats_string_pool_free`] and the module-release hook) always
//! removes the entry it counts.
//!
//! A block the *module* allocated but the runtime releases (a task's result, an
//! owned frame slot, a join's buffer) is the exception: those releases go through
//! [`crate::module_release`], whose hook this file installs on the first counted
//! allocation, so both ends of such a block are counted.
//!
//! [`report`] needs no flag of its own: only a measured build reaches it, and
//! a measured build always answers.
//!
//! # What a counter is worth
//!
//! Counts, byte totals and the size histogram are exact. They are *not* a
//! timing measurement: the shim adds a call and two atomics per allocation, so
//! wall-clock belongs to a build with the flag off. Reading a stats run's
//! duration as the program's duration is the one misuse this module invites.

use core::fmt::{self, Display, Formatter};
use std::sync::atomic::{AtomicU64, Ordering};

use std::os::raw::c_char;

use libc::c_void;

use axle_common::abi::alloc_report::{self, LINE_PREFIX};

use crate::alloc_track::{
    is_live, note_counted_string, take_counted_string, track_alloc, track_free, FOREIGN_FREES,
};
use crate::marshal::PoolBlock;
use crate::module_release::{ModuleRelease, MODULE_RELEASES};
use crate::{diag, exception, memory, profile, string_cache};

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

/// Requested sizes by power-of-two band. A flat array of atomics rather than a
/// lock: the shim sits in front of `malloc`, so it must not be able to block.
struct SizeHistogram {
    bands: [AtomicU64; BUCKETS],
}

impl SizeHistogram {
    const fn new() -> Self {
        Self {
            bands: [const { AtomicU64::new(0) }; BUCKETS],
        }
    }

    /// The band a request of `size` bytes belongs to.
    fn band_of(size: u64) -> usize {
        if size == 0 {
            return 0;
        }
        // `64 - leading_zeros` is the index of the highest set bit + 1, i.e. the
        // power-of-two band the size sits in.
        let band = (u64::BITS - size.leading_zeros()) as usize;
        band.min(BUCKETS - 1)
    }

    fn record(&self, size: u64) {
        self.bands[Self::band_of(size)].fetch_add(1, Ordering::Relaxed);
    }
}

static HISTOGRAM: SizeHistogram = SizeHistogram::new();

/// Record one allocation of `size` bytes.
///
/// Also installs the recorder the runtime's own releases of module-allocated
/// blocks report to: a block can only be counted out through here, so this is
/// the first moment a release of one can need counting.
fn note_alloc(size: u64) {
    MODULE_RELEASES.install(record_module_release);
    ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
    HISTOGRAM.record(size);
}

/// Record one release, whatever shim performed it — `free`, one of the sized
/// deallocators, or the old block a `realloc` handed back. One door, so the
/// counter cannot be updated by three of the four and forgotten by the
/// fourth.
fn note_free() {
    FREE_CALLS.fetch_add(1, Ordering::Relaxed);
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
/// The one shim counted on both sides: it is recorded as an allocation of
/// `size` bytes (the byte counter carries the whole new block) *and* as a
/// release of the old one. Without the second half, a program whose buffers
/// only ever grow reports a shortfall that is not a leak, and the
/// `allocs == frees` balance reading cannot hold for it. A growth the allocator
/// extends in place still moves the block on the ledger, which is what the
/// allocation side already assumed.
///
/// # Safety
///
/// Forwards to `libc::realloc` unchanged; the caller's obligations are
/// `realloc`'s own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    note_alloc(size as u64);
    note_free();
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
    note_free();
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
    note_free();
    FREED_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    track_free(ptr);
    memory::__axle_runtime_huge_free(ptr, size)
}

/// Counting stand-in for `__axle_runtime_buffer_realloc`.
///
/// Counted like [`__axle_stats_realloc`], both sides: the grow happens inside
/// the staticlib, where the libc `realloc` redirect cannot reach it, so a
/// program whose buffers only grow would otherwise read as never allocating.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the grow door's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_buffer_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    note_alloc(size as u64);
    note_free();
    track_free(ptr);
    let p = memory::__axle_runtime_buffer_realloc(ptr, size);
    track_alloc(p, size as u64);
    p
}

/// Counting stand-in for the string-buffer recycler's allocation.
///
/// The recycler is where a string buffer is actually taken from, so leaving it
/// uncounted would report a string-heavy program as nearly allocation-free.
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
    let base = unsafe { string_cache::axle_string_pool_alloc(total) };
    note_counted_string(base);
    base as *mut c_void
}

/// Counting stand-in for the string-buffer recycler's release. Sized, like the
/// huge tier's, so the bytes that came back are counted with it.
///
/// Counted only for a buffer [`__axle_stats_string_pool_alloc`] handed out: a
/// string the runtime built inside the staticlib was never counted out, and a
/// release with no allocation behind it would read as a free that balances
/// nothing.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the pool's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_string_pool_free(base: *mut c_void, total: usize) {
    release_string_block(base as *mut u8, total);
}

/// Counting stand-in for `axle_string_free`, the drop every owned `string`
/// takes.
///
/// The real one reaches the recycler from inside the staticlib, where no
/// module-level redirect sees its release; this stand-in releases through the
/// same counted door as [`__axle_stats_string_pool_free`], so a block is
/// counted once however its release is spelled. Null and a static literal free
/// nothing and count nothing, as in the real one.
///
/// # Safety
///
/// `ptr` is null or an owned-string data pointer, `axle_string_free`'s own
/// obligation.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_string_free(ptr: *const c_char) {
    // SAFETY: forwarded; the caller's contract is that of `axle_string_free`.
    if let Some(block) = unsafe { PoolBlock::behind(ptr) } {
        release_string_block(block.base, block.total);
    }
}

/// Return a string buffer to the recycler, counting the release when the
/// allocation was counted. The one door both string releases pass through.
fn release_string_block(base: *mut u8, total: usize) {
    note_string_release(base, total);
    // SAFETY: the caller's obligation is the pool's own — `base` is a live
    // buffer of class `total` or null.
    unsafe { string_cache::axle_string_pool_free(base, total) }
}

/// Count the release of the string buffer at `base`, when a counting shim
/// handed it out.
fn note_string_release(base: *mut u8, total: usize) {
    if take_counted_string(base) {
        note_free();
        FREED_BYTES.fetch_add(total as u64, Ordering::Relaxed);
    }
}

/// Count a release the runtime makes of a block the module allocated, for the
/// door in [`module_release`](crate::module_release).
///
/// Counted only for a block a shim counted out, the rule every other release in
/// this file follows, so a block the module never counted (an allocation made
/// before the redirect applied, or inside the staticlib) adds nothing on its way
/// back. Runs before the release itself, while the block is still readable.
fn record_module_release(release: ModuleRelease) {
    match release {
        ModuleRelease::Block(ptr) => {
            if is_live(ptr) {
                note_free();
                track_free(ptr);
            }
        }
        ModuleRelease::SizedBlock { base, bytes } => {
            if is_live(base) {
                note_free();
                FREED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
                track_free(base);
            }
        }
        ModuleRelease::String(ptr) => {
            // SAFETY: the door's contract — null or an owned-string data
            // pointer, still unreleased.
            if let Some(block) = unsafe { PoolBlock::behind(ptr) } {
                note_string_release(block.base, block.total);
            }
        }
    }
}

/// Counting stand-in for `axle_exception_free`.
///
/// A thrown exception is a module `malloc`, counted, and its release happens
/// inside the staticlib, where the libc `free` redirect cannot reach it; left
/// out, every caught exception reads as a leak. Null and the native-throw
/// placeholder free nothing and count nothing.
///
/// # Safety
///
/// Forwards unchanged; the caller's obligations are the exception free's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_exception_free(ptr: *mut u8) {
    if exception::is_heap_exception(ptr) {
        note_free();
        track_free(ptr as *mut c_void);
    }
    // SAFETY: forwarded verbatim.
    unsafe { exception::axle_exception_free(ptr) }
}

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
    use std::sync::Mutex;

    use super::*;

    /// The release tests read deltas of the process-wide counters, so they run
    /// one at a time.
    static COUNTER_READERS: Mutex<()> = Mutex::new(());

    /// The banding, at the two edges that decide every other bucket: a size is
    /// counted under the power of two it reaches, not the one it fits in.
    #[test]
    fn test_bucket_bands_by_highest_set_bit() {
        assert_eq!(SizeHistogram::band_of(0), 0);
        assert_eq!(SizeHistogram::band_of(1), 1);
        assert_eq!(SizeHistogram::band_of(2), 2);
        assert_eq!(SizeHistogram::band_of(3), 2);
        assert_eq!(SizeHistogram::band_of(4), 3);
        assert_eq!(SizeHistogram::band_of(255), 8);
        assert_eq!(SizeHistogram::band_of(256), 9);
    }

    /// A size past the last band saturates instead of indexing out of the
    /// array — the shim runs in front of `malloc` and must not panic there.
    #[test]
    fn test_bucket_saturates_at_the_last_band() {
        assert_eq!(SizeHistogram::band_of(u64::MAX), BUCKETS - 1);
        assert_eq!(SizeHistogram::band_of(1 << 40), BUCKETS - 1);
    }

    /// A release the runtime makes of a counted block is counted once, and the
    /// block is then no longer live, so a repeat adds nothing.
    #[test]
    fn test_module_release_of_a_counted_block_counts_once() {
        const FAKE_ADDRESS: usize = 0xA11C_0003_0000;
        let _serial = COUNTER_READERS
            .lock()
            .expect("a failed test poisons only itself");
        let block = FAKE_ADDRESS as *mut c_void;
        track_alloc(block, 8);
        let before = FREE_CALLS.load(Ordering::Relaxed);

        record_module_release(ModuleRelease::Block(block));
        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before + 1);

        record_module_release(ModuleRelease::Block(block));
        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before + 1);
    }

    /// A block no shim counted out adds nothing on its way back, and is not read
    /// as a foreign free either: the release did not pass through a shim.
    #[test]
    fn test_module_release_of_an_uncounted_block_counts_nothing() {
        const FAKE_ADDRESS: usize = 0xA11C_0004_0000;
        let _serial = COUNTER_READERS
            .lock()
            .expect("a failed test poisons only itself");
        let before = FREE_CALLS.load(Ordering::Relaxed);
        let foreign_before = FOREIGN_FREES.load(Ordering::Relaxed);

        record_module_release(ModuleRelease::Block(FAKE_ADDRESS as *mut c_void));

        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before);
        assert_eq!(FOREIGN_FREES.load(Ordering::Relaxed), foreign_before);
    }

    /// A sized release counts once and adds the bytes that came back.
    #[test]
    fn test_module_release_of_a_counted_sized_block_adds_its_bytes() {
        const FAKE_ADDRESS: usize = 0xA11C_0005_0000;
        const BLOCK_BYTES: usize = 40;
        let _serial = COUNTER_READERS
            .lock()
            .expect("a failed test poisons only itself");
        let block = FAKE_ADDRESS as *mut c_void;
        track_alloc(block, BLOCK_BYTES as u64);
        let freed_before = FREED_BYTES.load(Ordering::Relaxed);

        record_module_release(ModuleRelease::SizedBlock {
            base: block,
            bytes: BLOCK_BYTES,
        });

        assert!(FREED_BYTES.load(Ordering::Relaxed) >= freed_before + BLOCK_BYTES as u64);
    }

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
