//! Thread-local recycling pool for spawn-args / coroutine-frame blocks.
//!
//! `axle_spawn_args_alloc` / `_free` (in [`crate::spawn_args`]) box the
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
//! **A block freed on another thread than the one that allocated it parks on
//! the freeing thread**, whether or not the process has spawned. That is
//! sound because the pool is only a cache in front of one allocator: every
//! block, wherever it was minted, came from `std::alloc` with
//! `(size, FRAME_ALIGN)`, so any thread may hand it out again or deallocate
//! it. What crossing costs is reuse, not safety — a spawn-args block minted on
//! the spawner and freed on an OS-thread worker refills the worker's pool, not
//! the spawner's — and the cost is bounded: `BUCKET_CAP` blocks per size per
//! thread, returned by `teardown` when a runtime thread ends. The same-thread
//! case, a carrier minting and releasing its own tasks' frames, is the one the
//! pool exists for, and it keeps recycling after the first spawn.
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
//! compiler produces. The runtime owns
//! every thread it spawns, so it has a point of its own to free at.

use alloc::alloc::{self as heap, Layout};
use core::ptr;

use axle_common::limits;

use crate::lazy_slot::LazySlot;

/// Alignment of every frame block: the allocation alignment every tier
/// guarantees, which is what a frame member as wide as a SIMD vector is
/// entitled to assume from the codegen side. The one definition;
/// `axle_spawn_args_alloc` allocates through this pool and its teardown
/// asserts the slot width divides it.
pub(crate) const FRAME_ALIGN: usize = limits::ALLOCATION_ALIGN as usize;

/// Upper bound on parked blocks per size class. Caps idle memory at
/// `CAP × size` per distinct frame size; beyond it `free` returns the
/// block to the global allocator instead of parking it. 1024 covers a
/// deep burst of same-shape coroutines (a fan-out of N identical async
/// calls) without unbounded retention once the burst drains.
const BUCKET_CAP: usize = 1024;

thread_local! {
    // No drop glue (see the module header): minted on first use, freed by
    // `teardown`.
    static POOL: LazySlot<FramePool> = const { LazySlot::new() };
}

/// Run `f` against this thread's pool, minting it on first use.
///
/// Total: an empty pool reads as "nothing parked", with no third answer.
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
            // Unreachable: a block is pooled only after `alloc` built this same
            // layout. Leaking the bucket is the safe direction, against a
            // `dealloc` with a layout the block was not allocated under, and a
            // panic in `drop` would abort the thread's teardown.
            let Ok(layout) = Layout::from_size_align(*size, FRAME_ALIGN) else {
                continue;
            };
            for &ptr in blocks {
                // SAFETY: every pooled `ptr` was produced by
                // `std::alloc::alloc` with exactly this `(size,
                // FRAME_ALIGN)` layout (the bucket key is the alloc
                // size) and handed to the pool by `free` without being
                // released elsewhere — so this is its single dealloc.
                unsafe { heap::dealloc(ptr, layout) };
            }
        }
    }
}

/// Reuse a parked block of `size` bytes, or allocate a fresh one.
/// Returns null on a zero size or allocation failure.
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
    unsafe { heap::alloc(layout) }
}

/// Park a block on this thread for reuse, or release it if its size bucket
/// is full. The block may have been minted on another thread — see the
/// module header for why that parks too.
///
/// # Safety
/// `ptr` came from [`alloc`] (on any thread) with this exact `size` and has
/// not been freed; the caller relinquishes ownership.
pub(crate) unsafe fn free(ptr: *mut u8, size: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    let parked = with_pool(|pool| {
        let bucket = pool.bucket_or_default(size);
        if bucket.len() < BUCKET_CAP {
            bucket.push(ptr);
            true
        } else {
            false
        }
    });
    if parked {
        return;
    }
    let Ok(layout) = Layout::from_size_align(size, FRAME_ALIGN) else {
        return;
    };
    // SAFETY: the bucket is full, so the block bypasses the pool — `ptr` was
    // alloc'd with this `(size, FRAME_ALIGN)` layout and is released exactly
    // once here.
    unsafe { heap::dealloc(ptr, layout) };
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::spawn_latch::test_override;

    /// How many blocks of `size` this thread's pool holds.
    fn parked(size: usize) -> usize {
        with_pool(|pool| pool.bucket(size).map_or(0, |list| list.len()))
    }

    #[test]
    fn test_alloc_free_roundtrip_reuses_block() {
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

    /// The carrier pool latches the process as threaded at its first spawn;
    /// recycling must survive that, or every program that spawns pays the
    /// allocator on each frame. Asked of the pool's contents rather than of
    /// the returned address: a global allocator may hand a just-freed block
    /// straight back, which would read as a recycle that never happened.
    #[test]
    fn test_free_keeps_parking_once_a_thread_exists() {
        // A size no sibling test uses, so the count below is this test's own.
        const SIZE: usize = 88;
        let _threaded = test_override::force(true);
        // SAFETY: every block is freed once with the size it was minted at.
        unsafe {
            let a = alloc(SIZE);
            assert!(!a.is_null());
            let before = parked(SIZE);
            free(a, SIZE);
            assert_eq!(parked(SIZE), before + 1, "the block must be parked");
            assert_eq!(alloc(SIZE), a, "and handed back by the next alloc");
            free(a, SIZE);
        }
    }

    /// A block minted on one thread and released on another parks on the
    /// releasing thread, which may hand it out again and returns it at its
    /// teardown — the spawn-args path, minted by the spawner and freed by
    /// the worker.
    #[test]
    fn test_a_block_freed_on_another_thread_parks_there() {
        const SIZE: usize = 104;
        // SAFETY: a fresh block, moved to the worker as an address; nothing
        // on this thread touches it again.
        let minted = unsafe { alloc(SIZE) } as usize;
        assert_ne!(minted, 0);
        let recycled = thread::spawn(move || {
            let _threaded = test_override::force(true);
            // SAFETY: the worker is the block's one owner from here on.
            unsafe { free(minted as *mut u8, SIZE) };
            let held = parked(SIZE);
            // SAFETY: the parked block is popped and released once, at the
            // size it was minted at.
            let again = unsafe {
                let block = alloc(SIZE);
                free(block, SIZE);
                block
            } as usize;
            teardown();
            (held, again)
        })
        .join()
        .expect("the worker completes");
        assert_eq!(
            recycled,
            (1, minted),
            "the worker reused the block it parked"
        );
    }

    #[test]
    fn test_teardown_returns_the_parked_blocks_and_can_run_twice() {
        // The pool has no destructor: without this call the blocks leak.
        unsafe {
            let a = alloc(48);
            free(a, 48);
        }
        assert_eq!(parked(48), 1, "the block was parked, so teardown has work");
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
