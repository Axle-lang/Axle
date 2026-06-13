//! Thread-local recycling pool for spawn-args / coroutine-frame blocks.
//!
//! `axle_spawn_args_alloc` / `_free` (in [`crate::thread`]) box the
//! argument struct of a `spawn` and the state-machine frame of every
//! `async fn`. In a server loop those blocks are minted and released
//! once per request, all the same size, all on the event-loop thread —
//! so hitting the global allocator each time is pure overhead.
//!
//! This pool keeps a per-size free-list on the owning thread: `free`
//! parks the block, the next same-size `alloc` pops it. A cold size
//! (or a full bucket) falls straight through to `std::alloc`. The pool
//! deallocates everything it still holds when the thread exits, so a
//! block alloc'd on one thread and freed on another (the OS-thread
//! spawn-args path, where the worker frees) stays sound: whichever
//! thread holds it at exit returns it to the global allocator with the
//! same `(size, ALIGN)` layout it was created with.
//!
//! Frames are returned uninitialised exactly as `std::alloc::alloc`
//! would — codegen stores `__state` and every field it later reads, so
//! a recycled block is no less defined than a fresh one.
//!
//! The cross-thread alloc/free soundness relies on the global allocator
//! being thread-safe — the default `std::alloc` is; a `#[global_allocator]`
//! built on thread-local arenas would not be, and is unsupported here.

use std::alloc::Layout;
use std::cell::RefCell;
use std::collections::HashMap;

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
    static POOL: RefCell<FramePool> = RefCell::new(FramePool::default());
}

#[derive(Default)]
struct FramePool {
    buckets: HashMap<usize, Vec<*mut u8>>,
}

impl Drop for FramePool {
    fn drop(&mut self) {
        for (&size, blocks) in &self.buckets {
            let Ok(layout) = Layout::from_size_align(size, FRAME_ALIGN) else {
                continue;
            };
            for &ptr in blocks {
                // SAFETY: every pooled `ptr` was produced by
                // `std::alloc::alloc` with exactly this `(size,
                // FRAME_ALIGN)` layout (the bucket key is the alloc
                // size) and handed to the pool by `free` without being
                // released elsewhere — so this is its single dealloc.
                unsafe { std::alloc::dealloc(ptr, layout) };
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
        return std::ptr::null_mut();
    }
    let pooled = POOL.with(|p| p.borrow_mut().buckets.get_mut(&size).and_then(Vec::pop));
    if let Some(ptr) = pooled {
        return ptr;
    }
    let Ok(layout) = Layout::from_size_align(size, FRAME_ALIGN) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `layout` has a non-zero size (checked) and a valid
    // alignment; the returned block is exclusively owned by the caller.
    unsafe { std::alloc::alloc(layout) }
}

/// Park a block for reuse, or release it if its size bucket is full.
///
/// # Safety
/// `ptr` came from [`alloc`] with this exact `size` and has not been
/// freed; the caller relinquishes ownership.
pub(crate) unsafe fn free(ptr: *mut u8, size: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    let parked = POOL.with(|p| {
        let mut pool = p.borrow_mut();
        let bucket = pool.buckets.entry(size).or_default();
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
    // SAFETY: the bucket is full, so this block bypasses the pool —
    // `ptr` was alloc'd with this `(size, FRAME_ALIGN)` layout and is
    // released exactly once here.
    unsafe { std::alloc::dealloc(ptr, layout) };
}

#[cfg(test)]
mod tests {
    use super::*;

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
