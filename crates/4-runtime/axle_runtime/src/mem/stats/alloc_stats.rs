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
//! Every string release reaches the recycler's own release door, which reports
//! it to the module-release hook: the counting stand-ins, the exception free,
//! thread teardown, `printf` and the marshalling helpers alike. A counted base
//! therefore leaves the membership set on its first release, and a base the
//! recycler reissues to a string the runtime builds is never counted back.
//!
//! A block the *module* allocated but the runtime releases (a task's result, an
//! owned frame slot, a join's buffer) is the exception: those releases go through
//! [`crate::module_release`], whose hook this file installs on its first
//! counted allocation, so both ends of such a block are counted.
//!
//! [`report`] needs no flag of its own: only a measured build reaches it, and
//! a measured build always answers.
//!
//! # Freed blocks are filled
//!
//! A block the tracker knows is overwritten with [`crate::block_cache::freed_fill`]'s pattern
//! before it goes back, at its requested size and never past what it holds, so a
//! read through a stale pointer cannot pass for the old value. A block no shim
//! handed out is never written, and a profiled run fills nothing.
//!
//! # What a counter is worth
//!
//! Counts, byte totals and the size histogram are exact. They are *not* a
//! timing measurement: the shim adds a call and two atomics per allocation, so
//! wall-clock belongs to a build with the flag off. Reading a stats run's
//! duration as the program's duration is the one misuse this module invites.

mod module_release_count;
mod released_fill;
mod resize;

use core::ffi::c_char;
use core::sync::atomic::{AtomicU64, Ordering};

use libc::c_void;

use crate::alloc_track::{
    note_counted_string, take_counted_string, track_alloc, track_free, Returned,
};
use crate::marshal::PoolBlock;
use crate::module_release::MODULE_RELEASES;
use crate::{exception, memory, string_cache};
use module_release_count::record_module_release;
use released_fill::BlockExtent;
pub use resize::{__axle_stats_buffer_realloc, __axle_stats_realloc};

/// One bucket per power of two, `[2^i, 2^(i+1))`, plus bucket 0 for a
/// zero-byte request. Sizes at or above `2^(BUCKETS-1)` land in the last
/// bucket — a single "huge" tail is enough, since the interesting question
/// there is *whether* such an allocation happened, not its exact width.
const BUCKETS: usize = 32;

/// Blocks an allocating shim handed out (`malloc` / `calloc` / `realloc`). A
/// request that came back empty is no block.
pub(crate) static ALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
/// Bytes those calls asked for, before any allocator rounding.
pub(crate) static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
/// Releases of blocks a shim handed out. A null pointer and a block no shim
/// knows are left out, so neither can balance a leak.
pub(crate) static FREE_CALLS: AtomicU64 = AtomicU64::new(0);
/// Calls to a resizing shim, counted apart from the allocations and releases
/// each of them also is.
pub(crate) static REALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
/// Bytes returned through the one deallocator that is told a size
/// (`__axle_runtime_huge_free`). Deliberately partial: `free` is handed a
/// pointer alone, and recovering its size would need a side table this must not
/// carry. Read as a floor on what came back, never as the complement of
/// [`ALLOC_BYTES`].
pub(crate) static FREED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Requested sizes by power-of-two band. A flat array of atomics rather than a
/// lock: the shim sits in front of `malloc`, so it must not be able to block.
pub(crate) struct SizeHistogram {
    pub(crate) bands: [AtomicU64; BUCKETS],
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

pub(crate) static HISTOGRAM: SizeHistogram = SizeHistogram::new();

/// Count and track the block at `ptr`, asked for as `size` bytes. A null `ptr`
/// handed nothing out.
fn note_block(ptr: *mut c_void, size: u64) {
    if ptr.is_null() {
        return;
    }
    note_alloc(size);
    track_alloc(ptr, size);
}

/// Count and fill the block at `ptr` ahead of its release, when the tracker knows
/// it. A second release of one block aborts here.
///
/// # Safety
///
/// `ptr` is null or a live block the caller releases right after, of the kind
/// `extent` describes.
unsafe fn retire_block(ptr: *mut c_void, extent: BlockExtent) {
    let returned = track_free(ptr);
    if returned.is_counted() {
        note_free();
    }
    if let Returned::Known { bytes } = returned {
        // SAFETY: the caller's contract; the tracker knows the block.
        unsafe { extent.fill_released(ptr, bytes) };
    }
}

/// Record one allocation of `size` bytes.
///
/// Also installs the recorder the runtime's own releases of module-allocated
/// blocks report to: the first allocation stores it and every later one only
/// loads. A block can only be counted out through here, so no release can need
/// counting earlier.
fn note_alloc(size: u64) {
    MODULE_RELEASES.install(record_module_release);
    ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
    HISTOGRAM.record(size);
}

/// Record one release, whatever shim performed it — `free`, one of the sized
/// deallocators, or the old block a resize handed back. One door, so the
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
    let p = libc::malloc(size);
    note_block(p, size as u64);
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
    let p = libc::calloc(nmemb, size);
    note_block(p, bytes);
    p
}

/// Counting stand-in for `free`.
///
/// # Safety
///
/// Fills the block, then forwards to `libc::free`; the caller's obligations are
/// `free`'s own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_free(ptr: *mut c_void) {
    // SAFETY: `ptr` is null or a live libc block, released just below.
    unsafe { retire_block(ptr, BlockExtent::Allocator) };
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
    let p = memory::__axle_runtime_huge_alloc(size);
    note_block(p, size as u64);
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
    let p = memory::__axle_runtime_huge_calloc(nmemb, size);
    note_block(p, bytes);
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
    if !ptr.is_null() {
        FREED_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    }
    // SAFETY: `ptr` is null or a live huge-tier block, released just below.
    unsafe { retire_block(ptr, BlockExtent::Stated(size)) };
    memory::__axle_runtime_huge_free(ptr, size)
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
    // SAFETY: forwarded verbatim.
    let base = unsafe { string_cache::axle_string_pool_alloc(total) };
    if !base.is_null() {
        note_alloc(total as u64);
        note_counted_string(base, total);
    }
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

/// Return a string buffer to the recycler, whose release door counts it when
/// the allocation was counted.
fn release_string_block(base: *mut u8, total: usize) {
    // SAFETY: the caller's obligation is the pool's own — `base` is a live
    // buffer of class `total` or null.
    unsafe { string_cache::axle_string_pool_free(base, total) }
}

/// Count and fill the string buffer at `base`, when a counting shim handed it
/// out. Reached through the module-release hook the recycler's release door
/// reports to, ahead of the recycler taking the buffer back.
fn note_string_release(base: *mut u8, total: usize) {
    if let Some(counted) = take_counted_string(base) {
        note_free();
        FREED_BYTES.fetch_add(total as u64, Ordering::Relaxed);
        // SAFETY: the release door holds a live buffer of `total` bytes and has
        // not yet written its free-list link.
        unsafe { BlockExtent::Stated(total).fill_released(base.cast(), counted as u64) };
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
/// The caller's obligations are the exception free's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_exception_free(ptr: *mut u8) {
    // SAFETY: the caller's contract; the object is released once, by the
    // counted `free`, after its message has been read.
    unsafe {
        exception::free_exception_through(ptr, |object| __axle_stats_free(object));
    }
}

/// The release tests read deltas of the process-wide counters, so they run one
/// at a time.
#[cfg(test)]
pub(crate) static SERIAL_COUNTER_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use axle_common::limits;

    use super::*;
    use crate::alloc_track::{block_no_shim_saw, FOREIGN_FREES};
    use crate::marshal;
    use crate::module_release::ModuleRelease;

    /// The length word ahead of a string's bytes.
    const HEADER: usize = limits::STRING_HEADER_SIZE as usize;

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
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        // SAFETY: a counted block, released once after both reports of it.
        unsafe {
            let block = __axle_stats_malloc(8);
            let before = FREE_CALLS.load(Ordering::Relaxed);

            record_module_release(ModuleRelease::Block(block));
            assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before + 1);

            record_module_release(ModuleRelease::Block(block));
            assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before + 1);
            libc::free(block);
        }
    }

    /// A release of a block no shim handed out is reported apart and left out of
    /// the releases, so it cannot balance a leak; null is no release at all.
    #[test]
    fn test_free_of_an_unknown_block_or_null_counts_no_release() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let before = FREE_CALLS.load(Ordering::Relaxed);
        let foreign_before = FOREIGN_FREES.load(Ordering::Relaxed);

        // SAFETY: a plain libc block released once, and a null.
        unsafe {
            __axle_stats_free(block_no_shim_saw(8));
            __axle_stats_free(core::ptr::null_mut());
            __axle_stats_huge_free(core::ptr::null_mut(), 0);
        }

        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before);
        assert!(FOREIGN_FREES.load(Ordering::Relaxed) > foreign_before);
    }

    /// An allocation that came back empty hands nothing out, so the null it is
    /// later released as balances with it.
    #[test]
    fn test_empty_allocation_is_not_counted() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let before = ALLOC_CALLS.load(Ordering::Relaxed);

        // SAFETY: a zero-size request allocates nothing.
        let empty = unsafe { __axle_stats_huge_alloc(0) };

        assert!(empty.is_null());
        assert_eq!(ALLOC_CALLS.load(Ordering::Relaxed), before);
    }

    /// The threads of the test below, and the blocks each cycles.
    const THREADS: usize = 4;
    const CYCLES: usize = 200;

    /// Threads allocating and releasing together balance, with no block read as
    /// a second release when the allocator hands an address from one to another.
    #[test]
    fn test_counted_blocks_cycled_across_threads_balance() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let allocs = ALLOC_CALLS.load(Ordering::Relaxed);
        let frees = FREE_CALLS.load(Ordering::Relaxed);

        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                std::thread::spawn(|| {
                    for size in 1..=CYCLES {
                        // SAFETY: allocated and released here, once.
                        unsafe { __axle_stats_free(__axle_stats_malloc(size)) };
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("a worker panicked");
        }

        let cycled = (THREADS * CYCLES) as u64;
        assert_eq!(ALLOC_CALLS.load(Ordering::Relaxed), allocs + cycled);
        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), frees + cycled);
    }

    /// A block no shim counted out adds nothing on its way back, and is not read
    /// as a foreign free either: the release did not pass through a shim.
    #[test]
    fn test_module_release_of_an_uncounted_block_counts_nothing() {
        const FAKE_ADDRESS: usize = 0xA11C_0004_0000;
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let before = FREE_CALLS.load(Ordering::Relaxed);
        let foreign_before = FOREIGN_FREES.load(Ordering::Relaxed);

        record_module_release(ModuleRelease::Block(FAKE_ADDRESS as *mut c_void));

        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before);
        assert_eq!(FOREIGN_FREES.load(Ordering::Relaxed), foreign_before);
    }

    /// The byte length of the string the release tests build.
    const STRING_LEN: usize = 3;

    /// A counted string buffer holding [`STRING_LEN`] bytes, as its data pointer.
    fn counted_string() -> *const c_char {
        let total = HEADER + STRING_LEN + 1;
        // SAFETY: a fresh pool block of `total` bytes, written through its own
        // length header and NUL before anything reads it.
        unsafe {
            let base = __axle_stats_string_pool_alloc(total) as *mut u8;
            assert!(!base.is_null());
            *(base as *mut i64) = STRING_LEN as i64;
            *base.add(HEADER + STRING_LEN) = 0;
            base.add(HEADER) as *const c_char
        }
    }

    /// A counted string the runtime releases through the plain string free,
    /// not through a counting stand-in, is still counted once: the recycler's
    /// own release door reports it.
    #[test]
    fn test_counted_string_released_by_the_runtime_free_counts_once() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let string = counted_string();
        let before = FREE_CALLS.load(Ordering::Relaxed);

        // SAFETY: an owned string the test built, released once.
        unsafe { marshal::axle_string_free(string) };

        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before + 1);
    }

    /// The counting stand-in and the recycler door do not both count one
    /// release.
    #[test]
    fn test_counted_string_released_by_the_stand_in_counts_once() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let string = counted_string();
        let before = FREE_CALLS.load(Ordering::Relaxed);

        // SAFETY: an owned string the test built, released once.
        unsafe { __axle_stats_string_free(string) };

        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before + 1);
    }

    /// A buffer no shim counted out adds nothing on its way back.
    #[test]
    fn test_uncounted_string_release_counts_nothing() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        let total = HEADER + STRING_LEN + 1;
        let before = FREE_CALLS.load(Ordering::Relaxed);

        // SAFETY: a fresh pool block taken and returned with one total.
        unsafe {
            let base = string_cache::axle_string_pool_alloc(total);
            assert!(!base.is_null());
            string_cache::axle_string_pool_free(base, total);
        }

        assert_eq!(FREE_CALLS.load(Ordering::Relaxed), before);
    }

    /// A sized release counts once and adds the bytes that came back.
    #[test]
    fn test_module_release_of_a_counted_sized_block_adds_its_bytes() {
        const BLOCK_BYTES: usize = 40;
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        // SAFETY: a counted block, released once below.
        let block = unsafe { __axle_stats_malloc(BLOCK_BYTES) };
        let freed_before = FREED_BYTES.load(Ordering::Relaxed);

        record_module_release(ModuleRelease::SizedBlock {
            base: block,
            bytes: BLOCK_BYTES,
        });

        assert!(FREED_BYTES.load(Ordering::Relaxed) >= freed_before + BLOCK_BYTES as u64);
        // SAFETY: the report above released nothing.
        unsafe { libc::free(block) };
    }
}
