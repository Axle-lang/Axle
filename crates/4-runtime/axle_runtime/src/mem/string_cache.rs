//! The string-buffer recycler — [`BlockCache`] at a string's grain.
//!
//! # Why strings, and why this is the one that pays
//!
//! Measured on the bench corpus (`tests/bench/alloc-baseline.md`), the
//! allocation volume of this language is not objects: it is string buffers.
//! `word_freq_topk` takes **three million** of them at a mean of 17 bytes,
//! `hashmap_string` half a million, all in the 8..32-byte band — one block per
//! element, taken and released. Thirteen of the seventeen benches allocate
//! fewer than a hundred times in total and have no allocation problem at all.
//!
//! Every one of those blocks is the same handful of sizes and dies almost
//! immediately, which is exactly the stream a size-classed LIFO collapses into
//! a pointer pop.
//!
//! # The invariant, and why it holds here
//!
//! A recycled block must be physically as large as its class claims, so **both
//! ends** of every string buffer must go through this cache. That is checkable
//! rather than hoped for, because the layout has exactly one allocation site
//! and one free site:
//!
//! * `marshal::alloc_string_uninit` — the single owner of the
//!   `[ i64 len | bytes | NUL ]` layout, which `alloc_string`,
//!   `alloc_string_raw` and `AxleString::build` all funnel through.
//! * `axle_string_free` — the single drop path codegen emits, which recovers
//!   the length from the header and so knows the same `total` the allocation
//!   used.
//!
//! Codegen's inlined clone fast path is the third participant: it duplicates
//! the *formula*, not the allocator, so it calls [`axle_string_pool_alloc`]
//! rather than the raw allocator. That keeps the inlined shape to a single
//! out-of-line call, so the header stores and the `memcpy` around it stand as
//! codegen emits them.
//!
//! # Out of memory raises, it does not abort
//!
//! A failed string allocation must reach `AxleString::build`'s
//! `IllegalStateException`, so this pool returns null where the `Shared<T>`
//! instance aborts. That difference is the whole reason [`BlockCache`] splits
//! `try_alloc` from `alloc`.
//!
//! # Grain
//!
//! Eight bytes, not sixteen: a string buffer's alignment requirement is its
//! `i64` length word, and the dominant allocation in the corpus is an 8-byte
//! total. Rounding those to 16 would double the memory of the single most
//! common block in the language to buy nothing.

use std::cell::UnsafeCell;

use crate::block_cache::BlockCache;

/// A string buffer's alignment requirement: the `i64` length header at its base.
const ALIGN: usize = 8;

/// Size-class granularity. Equal to [`ALIGN`], so every class size is a valid,
/// aligned `Layout` and the rounding waste is at most 7 bytes.
const CLASS_STEP: usize = ALIGN;

/// Number of pooled classes: totals in `[8, 1024]`. Chosen to cover the corpus's
/// whole measured band with room over it — beyond 1 KiB a string allocation is
/// rare enough that the allocator's own path is not worth displacing.
const NUM_CLASSES: usize = 128;

/// This tier's instance. The mechanism is [`BlockCache`]; what belongs here is
/// the grain a string buffer needs and the two ABI symbols its two ends call.
type Cache = BlockCache<ALIGN, CLASS_STEP, NUM_CLASSES>;

thread_local! {
    /// Per-thread string-buffer cache. `UnsafeCell` rather than `RefCell`: TLS
    /// is single-mutator and neither entry point re-enters, so the runtime
    /// borrow check would be dead weight on every allocation.
    static CACHE: UnsafeCell<Cache> = const { UnsafeCell::new(Cache::EMPTY) };
}

/// Take a string buffer of at least `total` bytes — `[ i64 len | bytes | NUL ]`
/// — from this thread's free-list, else from the global allocator. Returns the
/// **base** pointer, or **null** when the allocation fails.
///
/// Null rather than an abort: the caller turns it into a raised
/// `IllegalStateException`, which is the contract `alloc_string_uninit` and
/// codegen's clone fast path both already implement.
///
/// # Safety
/// `extern "C"` ABI boundary. The block is uninitialised and owned by the
/// caller, which must return it through [`axle_string_pool_free`] with the same
/// `total` so the class — and thus the dealloc layout — matches.
#[no_mangle]
pub unsafe extern "C" fn axle_string_pool_alloc(total: usize) -> *mut u8 {
    // SAFETY: single-mutator TLS, no re-entrancy (see module doc). The slot
    // carries no drop glue, so it is reachable at every point in a thread's
    // life — which matters here: the message buffer releases into this pool
    // from inside `thread_teardown::run`.
    CACHE.with(|c| unsafe { (*c.get()).try_alloc(total) })
}

/// Return a string buffer to this thread's free-list, or to the global
/// allocator when its class is full or un-pooled. A null `base` is a no-op.
///
/// `total` must be the `HEADER + len + 1` the allocation used; `axle_string_free`
/// recovers it from the length header it is about to release.
///
/// # Safety
/// `extern "C"` ABI boundary. `base` must be a live buffer previously returned
/// by [`axle_string_pool_alloc`] for the same `total`, no longer referenced.
#[no_mangle]
pub unsafe extern "C" fn axle_string_pool_free(base: *mut u8, total: usize) {
    // SAFETY: as on the allocation side.
    CACHE.with(|c| unsafe { (*c.get()).free(base, total) });
}

/// Return every buffer this thread still holds to the global allocator — the
/// **last** participant of [`crate::thread_teardown::run`], since the message
/// buffer releases into this pool as it is torn down. Idempotent.
pub(crate) fn teardown() {
    // SAFETY: as on the allocation side.
    CACHE.with(|c| unsafe { (*c.get()).drain() });
}

/// Buffers this thread retains across every class — the one observation the
/// teardown claim is testable through.
#[cfg(test)]
pub(crate) fn retained_blocks() -> u32 {
    // SAFETY: as on the allocation side.
    CACHE.with(|c| unsafe { (*c.get()).retained() })
}

#[cfg(test)]
mod tests {
    use std::ptr;
    use std::thread;

    use super::*;

    /// The round-trip the two ends perform, at the size the corpus allocates
    /// three million times: a freed buffer comes straight back.
    #[test]
    fn test_pool_recycles_a_small_string_buffer() {
        thread::spawn(|| {
            // A 7-byte word: header + payload + NUL = 16.
            let total = 8 + 7 + 1;
            // SAFETY: allocated here, returned here, unreferenced after each free.
            unsafe {
                let a = axle_string_pool_alloc(total);
                assert!(!a.is_null());
                assert_eq!(a as usize % ALIGN, 0, "the length word must be aligned");
                axle_string_pool_free(a, total);
                assert_eq!(
                    axle_string_pool_alloc(total),
                    a,
                    "the same class must pop the freed buffer"
                );
                axle_string_pool_free(a, total);
            }
        })
        .join()
        .unwrap();
    }

    /// Two different word lengths in different classes do not share a block —
    /// the failure this would hide is a buffer handed out shorter than its
    /// class promises, which the NUL write then overruns.
    #[test]
    fn test_pool_keeps_classes_apart() {
        thread::spawn(|| {
            // SAFETY: as above.
            unsafe {
                let short = axle_string_pool_alloc(16);
                axle_string_pool_free(short, 16);
                let long = axle_string_pool_alloc(64);
                assert_ne!(long, short);
                axle_string_pool_free(long, 64);
            }
        })
        .join()
        .unwrap();
    }

    /// A buffer larger than the pooled range still round-trips — it bypasses
    /// the cache on both ends, and the two ends must agree that it did.
    #[test]
    fn test_pool_passes_an_oversized_buffer_through() {
        thread::spawn(|| {
            let total = NUM_CLASSES * CLASS_STEP + 8;
            // SAFETY: as above.
            unsafe {
                let p = axle_string_pool_alloc(total);
                assert!(!p.is_null());
                ptr::write_bytes(p, 0xEE, total);
                axle_string_pool_free(p, total);
            }
        })
        .join()
        .unwrap();
    }
}
