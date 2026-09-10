//! Thread-local recycling pool for spawn-args / coroutine-frame blocks.
//!
//! `axle_spawn_args_alloc` / `_free` (in [`crate::thread`]) box the
//! argument struct of a `spawn` and the state-machine frame of every
//! `async fn`. In a server loop those blocks are minted and released
//! once per request, all the same size, all on the event-loop thread —
//! so hitting the global allocator each time is pure overhead.
//!
//! This pool keeps a per-size free-list on the freeing thread: `free`
//! parks the block, the next same-size `alloc` pops it. A cold size
//! (or a full bucket) falls straight through to `std::alloc`. The pool
//! deallocates everything it still holds when its thread exits.
//!
//! Parking is confined to the single-threaded fast path. The free-list
//! is thread-local and keyed by the *freeing* thread, so it only stays
//! coherent while the freeing thread is necessarily the allocating one —
//! i.e. while the process has spawned no second thread. The OS-thread
//! spawn-args path frees a block on the worker, not the spawner; recycling
//! it there would park it into the worker's pool and starve the spawner's.
//! So once any thread is spawned (`crate::thread::threads_spawned()`),
//! `free` deallocates directly and the pool is bypassed. This is a
//! correctness-of-recycling choice, not a memory-safety one: both paths
//! release through the same global allocator with the same
//! `(size, ALIGN)` layout the block was created with.
//!
//! Frames are returned uninitialised exactly as `std::alloc::alloc`
//! would — codegen stores `__state` and every field it later reads, so
//! a recycled block is no less defined than a fresh one.
//!
//! The alloc/free soundness relies on the process allocator being
//! thread-safe. It is libc's `malloc` (`crate::global_alloc`), which every
//! C library makes thread-safe; an allocator built on thread-local arenas
//! would not be, and is unsupported here.
//!
//! The pool lives behind a raw pointer rather than in the thread-local
//! slot itself, and its blocks are returned by [`teardown`] at the end of
//! the thread body rather than by a destructor. A thread-local whose value
//! has drop glue makes the compiler emit a TLS teardown callback; the PE's
//! TLS directory references it, so it is a linker root `/OPT:REF` cannot
//! drop, and it reaches std's panic printer — in *every* binary the
//! compiler produces (`.claude/roadmap/perf.md` §6.9). The runtime owns
//! every thread it spawns, so it has a point of its own to free at.

use std::alloc::{self, Layout};
use std::ptr;

use crate::lazy_slot::LazySlot;
use crate::thread;

/// Frame blocks are allocated with 8-byte alignment (the widest scalar
/// Axle stores inline). Must match `axle_spawn_args_alloc`.
pub(crate) const FRAME_ALIGN: usize = 8;

/// Upper bound on parked blocks per size class. Caps idle memory at
/// `CAP × size` per distinct frame size; beyond it `free` returns the
/// block to the global allocator instead of parking it. 1024 covers a
/// deep burst of same-shape coroutines (a fan-out of N identical async
/// calls) without unbounded retention once the burst drains.
const BUCKET_CAP: usize = 1024;

thread_local! {
    // A raw pointer, `const`-initialised: the slot must carry no drop glue
    // (see the module header). The pool is minted on first use and freed
    // by `teardown`.
    //
    // `Cell<*mut _>` and not `RefCell<_>`, on the same single-mutator-TLS
    // precedent as the arena (`arena::ARENA`): every access below takes a
    // transient `&mut` inside a `with_pool` closure that makes no call able
    // to re-enter the pool, so no two live borrows ever overlap, and no
    // per-access borrow-flag check-and-branch lands on the
    // `spawn`/coroutine alloc/free hot path.
    static POOL: LazySlot<FramePool> = const { LazySlot::new() };
}

/// Run `f` against this thread's pool, minting it on first use.
///
/// Total: the slot builds the pool the first time and hands it back every
/// time after. A pool that is merely empty is what a thread starts with,
/// and `f` reads that as "nothing parked" — there is no third answer for a
/// caller to branch on.
fn with_pool<R>(f: impl FnOnce(&mut FramePool) -> R) -> R {
    POOL.with(|slot| slot.with(FramePool::default, f))
}

/// Return every block this thread's pool still holds, and forget the pool.
///
/// Called at the end of a thread the runtime spawned
/// ([`crate::thread`]). The main thread does not call it: process exit
/// reclaims the same memory, and nothing runs after it that could observe
/// the difference.
///
/// Idempotent — a second call finds a null slot and does nothing.
pub(crate) fn teardown() {
    POOL.with(|slot| slot.clear());
}

#[derive(Default)]
struct FramePool {
    /// One free-list per distinct frame size. Distinct sizes are few — the
    /// spawn-args struct size plus a handful of coroutine-frame sizes — so a
    /// linear scan over `(size, list)` pairs beats a `HashMap`: it spares the
    /// SipHash of the `usize` key on every alloc/free and keeps the whole
    /// structure a single small contiguous vector.
    buckets: Vec<(usize, Vec<*mut u8>)>,
}

impl FramePool {
    /// Free-list for `size`, or `None` when this size was never parked.
    fn bucket(&mut self, size: usize) -> Option<&mut Vec<*mut u8>> {
        self.buckets
            .iter_mut()
            .find(|(s, _)| *s == size)
            .map(|(_, list)| list)
    }

    /// Free-list for `size`, creating an empty one on first park.
    fn bucket_or_default(&mut self, size: usize) -> &mut Vec<*mut u8> {
        let idx = match self.buckets.iter().position(|(s, _)| *s == size) {
            Some(idx) => idx,
            None => {
                self.buckets.push((size, Vec::new()));
                self.buckets.len() - 1
            }
        };
        &mut self.buckets[idx].1
    }
}

impl Drop for FramePool {
    fn drop(&mut self) {
        for (size, blocks) in &self.buckets {
            let Ok(layout) = Layout::from_size_align(*size, FRAME_ALIGN) else {
                continue;
            };
            for &ptr in blocks {
                // SAFETY: every pooled `ptr` was produced by
                // `std::alloc::alloc` with exactly this `(size,
                // FRAME_ALIGN)` layout (the bucket key is the alloc
                // size) and handed to the pool by `free` without being
                // released elsewhere — so this is its single dealloc.
                unsafe { alloc::dealloc(ptr, layout) };
            }
        }
    }
}

/// Reuse a parked block of `size` bytes, or allocate a fresh one.
/// Returns null on a zero/negative size or allocation failure.
///
/// # Safety
/// `size` is the exact byte size the matching [`free`] will pass back.
pub(crate) unsafe fn alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return ptr::null_mut();
    }
    let pooled = with_pool(|pool| pool.bucket(size).and_then(Vec::pop));
    if let Some(ptr) = pooled {
        return ptr;
    }
    let Ok(layout) = Layout::from_size_align(size, FRAME_ALIGN) else {
        return ptr::null_mut();
    };
    // SAFETY: `layout` has a non-zero size (checked) and a valid
    // alignment; the returned block is exclusively owned by the caller.
    unsafe { alloc::alloc(layout) }
}

/// Park a block for reuse, or release it if its size bucket is full.
///
/// Pooling happens **only while the process is provably single-threaded**
/// (`!threads_spawned()`). The pool is a thread-local free-list keyed by
/// the *freeing* thread, so once a block can be alloc'd on one thread and
/// freed on another (the OS-thread spawn-args path, where the worker
/// frees), parking would recycle it into the wrong thread's pool — a
/// block alloc'd on thread A and parked on thread B is handed back to a
/// future thread-B `alloc`, while A never sees it again. That is not a
/// memory-safety fault (both threads use the same global allocator with
/// the same `(size, ALIGN)` layout), but it defeats the recycling
/// invariant and lets blocks migrate unpredictably between pools. Once
/// any thread has been spawned, every `free` deallocates directly so the
/// block returns straight to the global allocator on the thread that owns
/// it at this instant.
///
/// # Safety
/// `ptr` came from [`alloc`] with this exact `size` and has not been
/// freed; the caller relinquishes ownership.
pub(crate) unsafe fn free(ptr: *mut u8, size: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    // Only the single-threaded fast path may park: with no second thread
    // in existence, the freeing thread is necessarily the allocating one,
    // so the free-list stays coherent.
    let parked = if thread::threads_spawned() {
        false
    } else {
        with_pool(|pool| {
            let bucket = pool.bucket_or_default(size);
            if bucket.len() < BUCKET_CAP {
                bucket.push(ptr);
                true
            } else {
                false
            }
        })
    };
    if parked {
        // A block is parked only on the single-threaded fast path; a
        // parked block while threads exist would be the cross-pool drift
        // this gate exists to prevent.
        debug_assert!(
            !thread::threads_spawned(),
            "frame_pool::free parked a block after a thread was spawned",
        );
        return;
    }
    let Ok(layout) = Layout::from_size_align(size, FRAME_ALIGN) else {
        return;
    };
    // SAFETY: the block bypasses the pool (multi-threaded, or a full
    // bucket) — `ptr` was alloc'd with this `(size, FRAME_ALIGN)` layout
    // and is released exactly once here.
    unsafe { alloc::dealloc(ptr, layout) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn_latch::test_override;

    #[test]
    fn test_alloc_free_roundtrip_reuses_block() {
        // Recycling is the single-threaded fast path; pin the flag false
        // so a sibling test that spawned a thread can't make this flaky.
        let _g = test_override::force(false);
        unsafe {
            let a = alloc(64);
            assert!(!a.is_null());
            free(a, 64);
            // The next same-size alloc must hand back the parked block.
            let b = alloc(64);
            assert_eq!(a, b, "a freed block should be recycled");
            free(b, 64);
        }
    }

    #[test]
    fn test_frame_pool_cross_thread_free_does_not_recycle_into_wrong_pool() {
        // With threads spawned, `free` must NOT park into the local pool
        // (the freeing thread may not be the allocating one). The block is
        // released directly, so a subsequent same-size `alloc` cannot hand
        // the freed pointer back from the pool.
        let _g = test_override::force(true);
        // Start from a clean 64-bucket so a reused test thread's leftover
        // parked blocks can't taint the emptiness assertion below.
        with_pool(|pool| pool.buckets.retain(|(s, _)| *s != 64));
        unsafe {
            let a = alloc(64);
            assert!(!a.is_null());
            free(a, 64);
            let b = alloc(64);
            // `a` went back to the global allocator, not the pool, so `b`
            // is a fresh allocation. (A global allocator *may* coincidentally
            // hand back the same address, so we assert the pool stayed empty
            // rather than `a != b`.)
            let pool_empty = with_pool(|pool| {
                pool.buckets
                    .iter()
                    .find(|(s, _)| *s == 64)
                    .map(|(_, list)| list.is_empty())
                    .unwrap_or(true)
            });
            assert!(
                pool_empty,
                "multi-threaded free must not park into the pool"
            );
            free(b, 64);
        }
    }

    #[test]
    fn test_teardown_returns_the_parked_blocks_and_can_run_twice() {
        // The destructor this replaces was what freed a thread's parked
        // blocks; without an explicit call they would simply leak.
        let _g = test_override::force(false);
        unsafe {
            let a = alloc(48);
            free(a, 48);
        }
        let parked = with_pool(|pool| pool.bucket(48).map(|list| list.len()).unwrap_or(0));
        assert_eq!(parked, 1, "the block was parked, so teardown has work");
        teardown();
        let after = POOL
            .with(|slot| slot.with_existing(|pool| pool.buckets.len()))
            .unwrap_or(0);
        assert_eq!(after, 0, "teardown forgets the pool entirely");
        // Idempotent: the slot is null now, and a second call must not
        // reconstruct a `Box` from it.
        teardown();
    }

    #[test]
    fn test_alloc_zero_size_is_null() {
        unsafe {
            assert!(alloc(0).is_null());
        }
    }

    #[test]
    fn test_distinct_sizes_dont_collide() {
        let _g = test_override::force(false);
        unsafe {
            let a = alloc(32);
            let b = alloc(48);
            assert_ne!(a, b);
            free(a, 32);
            free(b, 48);
            // 32 reuses a, not b.
            assert_eq!(alloc(32), a);
            free(a, 32);
        }
    }
}
