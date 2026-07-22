//! Thread-local size-classed free-list cache for `Shared<T>` blocks.
//!
//! # Why it exists
//!
//! Every `new shared T()` allocates a fresh block and every last-strong drop
//! frees it. A churn-heavy program (a hot loop that allocates one node per
//! iteration and drops the previous) hands the global allocator a stream of
//! same-size `alloc` / `dealloc` pairs — a locked, general-purpose path that
//! dominates the refcount bench. This cache intercepts that pair: a freed
//! block is pushed onto a per-thread, per-size-class LIFO free-list instead of
//! returned to the allocator, and the next allocation of the same class pops
//! it back — a handful of unlocked instructions, no `malloc`/`free`.
//!
//! It is entered only through [`axle_shared_cache_alloc`] /
//! [`axle_shared_cache_free`], which `shared_obj`'s `axle_shared_alloc` /
//! `axle_shared_dealloc` / `release_weak` call in place of the raw
//! `alloc` / `dealloc`. Those two symbols have stable `#[no_mangle]` names so
//! the inlinable `runtime_native_alloc.ll` leaf can reference them across the
//! standalone-crate boundary exactly the way it already references
//! `__rust_alloc` — a crate-local `thread_local!` could not be named that way
//! (its symbol is mangled with the leaf crate's hash, which differs from the
//! linked staticlib's).
//!
//! # Size classes and the reuse invariant
//!
//! A request's total byte count (`HEADER_SIZE + user_size`) is rounded **up**
//! to the next [`CLASS_STEP`] multiple; the rounded value `class_bytes` is
//! both the class key and the size actually allocated, so every block in a
//! class is physically the same size and freely interchangeable. Because the
//! allocation always uses `class_bytes` — never the un-rounded total — a block
//! that once served a 24-byte total can safely serve a later 32-byte total in
//! the same class (both round to 32): the physical block is 32 bytes either
//! way. `axle_shared_alloc` re-initialises the whole header on reuse, so the
//! intrusive next-pointer this cache scribbles into a cached block's first
//! word is always overwritten before the block is handed back live.
//!
//! Totals above [`MAX_CACHED_BYTES`] bypass the cache entirely (straight to
//! `alloc` / `dealloc`) — large objects are rare and pooling them would pin
//! unbounded memory. Each class is depth-capped ([`DEPTH_CAP`]) so a
//! free-heavy phase cannot grow a thread's cache without bound; past the cap a
//! freed block is returned to the allocator.
//!
//! # Cross-thread frees
//!
//! A block allocated on one thread may be freed on another (an atomic,
//! `spawn`-crossing `Shared<T>`). Pushing it onto the freeing thread's cache
//! is sound — a block reaching this path is already logically dead (strong and
//! weak both zero), so any thread may recycle its raw storage. The only effect
//! is that storage migrates between per-thread caches, bounded by the per-class
//! cap.
//!
//! # Safety
//!
//! Every block handled here originated from `alloc` with a
//! `Layout::from_size_align(class_bytes, ALIGN)` computed identically on the
//! alloc and free sides, so the eventual `dealloc` layout always matches. The
//! `UnsafeCell` access is sound because TLS is single-mutator per thread and
//! neither entry point re-enters the cache (a cache miss / overflow calls the
//! global allocator, never back through these functions).

use std::alloc::{alloc, dealloc, handle_alloc_error, Layout};
use std::cell::UnsafeCell;
use std::ptr;

/// Payload alignment, in lock-step with `shared_obj::ALIGN`. Every cached
/// block is `class_bytes`-sized at this alignment; `class_bytes` is always a
/// multiple of it, so the returned pointer and the intrusive next-word store
/// are trivially aligned.
const ALIGN: usize = 16;

/// Size-class granularity in bytes. A total is rounded up to the next multiple
/// of this before it keys a class, so a class holds physically identical
/// blocks. Equal to [`ALIGN`], keeping every class size a valid, aligned
/// `Layout` and the rounding waste at most `CLASS_STEP - 1` bytes.
const CLASS_STEP: usize = ALIGN;

/// Number of cached size classes: totals in `[CLASS_STEP, MAX_CACHED_BYTES]`.
const NUM_CLASSES: usize = 64;

/// Largest total (bytes) the cache pools; above it, alloc/free go straight to
/// the global allocator. `NUM_CLASSES * CLASS_STEP` = 1024.
const MAX_CACHED_BYTES: usize = NUM_CLASSES * CLASS_STEP;

/// Maximum blocks retained per class per thread. Bounds a free-heavy phase:
/// the worst-case resident cache is `DEPTH_CAP * Σ class_bytes` per thread
/// (~2 MiB with every class saturated — unreachable in practice, where only a
/// handful of classes are live). Past the cap a freed block is returned to the
/// allocator instead of pooled, mirroring the arena freelist's chunk cap.
const DEPTH_CAP: u32 = 64;

/// Per-thread cache: one intrusive LIFO head + live depth per size class. A
/// cached block stores the next block's base pointer in its own first word
/// (the block is dead, so reusing its storage is sound).
struct Cache {
    heads: [*mut u8; NUM_CLASSES],
    depth: [u32; NUM_CLASSES],
}

thread_local! {
    /// Per-thread block cache. `UnsafeCell` rather than `RefCell`: TLS is
    /// single-mutator and neither entry point re-enters, so the runtime
    /// borrow check would be dead weight on every alloc/free.
    static CACHE: UnsafeCell<Cache> = const {
        UnsafeCell::new(Cache {
            heads: [ptr::null_mut(); NUM_CLASSES],
            depth: [0; NUM_CLASSES],
        })
    };
}

/// Round `total` up to the next [`CLASS_STEP`] multiple — the physical size a
/// class allocates. `total` is always `>= HEADER_SIZE` (16), so the result is
/// `>= CLASS_STEP`.
#[inline]
fn class_bytes(total: usize) -> usize {
    (total + (CLASS_STEP - 1)) & !(CLASS_STEP - 1)
}

/// Zero-based class index for a `class_bytes`-sized block, or `None` when the
/// size is outside the pooled range (too large, so it bypasses the cache).
#[inline]
fn class_index(class_bytes: usize) -> Option<usize> {
    if class_bytes == 0 || class_bytes > MAX_CACHED_BYTES {
        return None;
    }
    Some(class_bytes / CLASS_STEP - 1)
}

/// The backing layout for a `class_bytes`-sized block, or `None` when
/// `class_bytes` cannot form a valid `Layout` (overflow past `isize::MAX`).
#[inline]
fn class_layout(class_bytes: usize) -> Option<Layout> {
    Layout::from_size_align(class_bytes, ALIGN).ok()
}

/// Allocate a `total`-byte `Shared<T>` block (header + payload), returning the
/// **base** pointer of an uninitialised, `ALIGN`-aligned block of at least
/// `total` bytes — from this thread's free-list when a matching class is
/// cached, else from the global allocator. **Out-of-memory aborts the
/// process** (`handle_alloc_error`), the same policy as `axle_shared_alloc` /
/// `Rc::new`. `total` must be `> 0` (the caller rejects zero-size requests).
///
/// # Safety
/// `extern "C"` ABI boundary. The returned block is owned by the caller, which
/// must eventually return it via [`axle_shared_cache_free`] with the same
/// `total` (or one rounding to the same class) so the dealloc layout matches.
#[no_mangle]
pub unsafe extern "C" fn axle_shared_cache_alloc(total: usize) -> *mut u8 {
    let class = class_bytes(total);
    let Some(layout) = class_layout(class) else {
        // `class_bytes` overflowed a valid `Layout` — a request no allocator
        // can satisfy. Treat it as OOM, matching `axle_shared_alloc`.
        handle_alloc_error(Layout::new::<u8>());
    };
    if let Some(idx) = class_index(class) {
        // SAFETY: single-mutator TLS, no re-entrancy (see module doc).
        let cache = unsafe { &mut *CACHE.with(UnsafeCell::get) };
        let head = cache.heads[idx];
        if !head.is_null() {
            // Pop: the cached block's first word holds the next base pointer.
            // SAFETY: `head` is a live cached block of `class` bytes (>= 16),
            // so its first 8-byte word is in-bounds and was written by a prior
            // push with the same alignment.
            let next = unsafe { *(head as *const *mut u8) };
            cache.heads[idx] = next;
            cache.depth[idx] -= 1;
            return head;
        }
    }
    // Miss (or an un-pooled large class): fall through to the allocator.
    // SAFETY: `layout` is non-zero (`class >= CLASS_STEP`) and well-aligned.
    let mem = unsafe { alloc(layout) };
    if mem.is_null() {
        handle_alloc_error(layout);
    }
    mem
}

/// Return a `total`-byte block (its **base** pointer) to this thread's
/// free-list, or to the global allocator when the class is full or un-pooled.
/// `total` must be the same value (or one rounding to the same class) that
/// [`axle_shared_cache_alloc`] served the block for, so the class — and thus
/// the `dealloc` layout on an overflow — matches the original allocation. A
/// null `base` is a no-op.
///
/// # Safety
/// `extern "C"` ABI boundary. `base` must be a live block previously returned
/// by [`axle_shared_cache_alloc`] for a `total` in the same class, no longer
/// referenced by anyone.
#[no_mangle]
pub unsafe extern "C" fn axle_shared_cache_free(base: *mut u8, total: usize) {
    if base.is_null() {
        return;
    }
    let class = class_bytes(total);
    if let Some(idx) = class_index(class) {
        // SAFETY: single-mutator TLS, no re-entrancy (see module doc).
        let cache = unsafe { &mut *CACHE.with(UnsafeCell::get) };
        if cache.depth[idx] < DEPTH_CAP {
            // Push: stash the current head in the block's first word, then make
            // the block the new head. SAFETY: `base` owns >= `class` (>= 16)
            // bytes, so its first 8-byte word is in-bounds and aligned.
            unsafe { *(base as *mut *mut u8) = cache.heads[idx] };
            cache.heads[idx] = base;
            cache.depth[idx] += 1;
            return;
        }
        // Class full: fall through and return the block to the allocator.
    }
    // Un-pooled (large) or over the cap: dealloc directly. A missing layout
    // (overflow) is unreachable — `base` was allocated, so its class formed a
    // valid layout — but drop the block rather than risk a bad `dealloc`.
    if let Some(layout) = class_layout(class) {
        // SAFETY: `base` was allocated with this exact `class_layout` by
        // `axle_shared_cache_alloc` (identical rounding on both sides).
        unsafe { dealloc(base, layout) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `class_bytes` rounds a total up to the next `CLASS_STEP` and leaves an
    /// exact multiple untouched — the invariant that makes every block in a
    /// class physically interchangeable.
    #[test]
    fn test_class_bytes_rounds_up_to_step() {
        assert_eq!(class_bytes(16), 16);
        assert_eq!(class_bytes(17), 32);
        assert_eq!(class_bytes(24), 32);
        assert_eq!(class_bytes(32), 32);
        assert_eq!(class_bytes(33), 48);
    }

    /// The class index is dense from 0 and drops out of range above the pooled
    /// maximum, so an over-large request bypasses the cache.
    #[test]
    fn test_class_index_dense_and_bounded() {
        assert_eq!(class_index(16), Some(0));
        assert_eq!(class_index(32), Some(1));
        assert_eq!(class_index(MAX_CACHED_BYTES), Some(NUM_CLASSES - 1));
        assert_eq!(class_index(MAX_CACHED_BYTES + CLASS_STEP), None);
    }

    /// A free followed by an alloc of the same class hands back the *same*
    /// physical block — the whole point of the cache. Run on a dedicated
    /// thread so the per-thread cache starts empty and cannot be perturbed by
    /// a sibling test sharing the main thread's TLS.
    #[test]
    fn test_free_then_alloc_same_class_recycles_block() {
        std::thread::spawn(|| {
            // SAFETY: 24 rounds to class 32; the block is ours for the round-trip.
            let a = unsafe { axle_shared_cache_alloc(24) };
            assert!(!a.is_null());
            assert_eq!(a as usize % ALIGN, 0);
            unsafe { axle_shared_cache_free(a, 24) };
            // A same-class request (32 also rounds to class 32) must reuse `a`.
            let b = unsafe { axle_shared_cache_alloc(32) };
            assert_eq!(b, a, "same-class alloc must pop the freed block");
            unsafe { axle_shared_cache_free(b, 32) };
        })
        .join()
        .unwrap();
    }

    /// LIFO order: two frees then two allocs return the blocks most-recent
    /// first, and the pair are distinct live allocations.
    #[test]
    fn test_cache_is_lifo_and_distinct() {
        std::thread::spawn(|| {
            let a = unsafe { axle_shared_cache_alloc(48) };
            let b = unsafe { axle_shared_cache_alloc(48) };
            assert_ne!(a, b, "two live allocations must be distinct");
            unsafe { axle_shared_cache_free(a, 48) };
            unsafe { axle_shared_cache_free(b, 48) };
            // LIFO: `b` was pushed last, so it pops first.
            assert_eq!(unsafe { axle_shared_cache_alloc(48) }, b);
            assert_eq!(unsafe { axle_shared_cache_alloc(48) }, a);
            unsafe { axle_shared_cache_free(a, 48) };
            unsafe { axle_shared_cache_free(b, 48) };
        })
        .join()
        .unwrap();
    }

    /// A different class never hands back another class's block — the reuse
    /// invariant that keeps a smaller cached block from under-serving a larger
    /// request.
    #[test]
    fn test_alloc_does_not_cross_size_classes() {
        std::thread::spawn(|| {
            let small = unsafe { axle_shared_cache_alloc(16) }; // class 16
            unsafe { axle_shared_cache_free(small, 16) };
            // A class-32 request must NOT reuse the class-16 block.
            let big = unsafe { axle_shared_cache_alloc(32) };
            assert_ne!(big, small, "a larger class must not pop a smaller block");
            unsafe { axle_shared_cache_free(big, 32) };
        })
        .join()
        .unwrap();
    }

    /// Beyond the per-class depth cap the cache stops pooling: excess frees go
    /// back to the allocator, so the retained head chain never exceeds the cap.
    #[test]
    fn test_depth_cap_bounds_retained_blocks() {
        std::thread::spawn(|| {
            // Allocate cap+8 distinct blocks, then free them all: only `cap`
            // can be retained; the rest are returned to the allocator.
            let n = DEPTH_CAP as usize + 8;
            let mut blocks = Vec::with_capacity(n);
            for _ in 0..n {
                blocks.push(unsafe { axle_shared_cache_alloc(64) });
            }
            for b in &blocks {
                unsafe { axle_shared_cache_free(*b, 64) };
            }
            // Drain the class: at most `cap` allocations may come from the
            // pool (the retained chain); the cache must not have grown past it.
            let idx = class_index(class_bytes(64)).unwrap();
            let depth = CACHE.with(|c| unsafe { (*c.get()).depth[idx] });
            assert!(
                depth <= DEPTH_CAP,
                "retained depth {depth} must not exceed the cap {DEPTH_CAP}"
            );
            // Clean up the pooled blocks so the thread's cache doesn't leak
            // into the process's teardown accounting.
            for _ in 0..depth {
                let p = unsafe { axle_shared_cache_alloc(64) };
                // These were over-cap-freed originals; drop them for real.
                unsafe {
                    dealloc(p, class_layout(class_bytes(64)).unwrap());
                }
            }
        })
        .join()
        .unwrap();
    }

    /// A null free is a no-op, and a large (un-pooled) round-trip still works
    /// through the direct allocator path.
    #[test]
    fn test_null_free_and_large_bypass() {
        std::thread::spawn(|| {
            unsafe { axle_shared_cache_free(ptr::null_mut(), 32) };
            let big_total = MAX_CACHED_BYTES + CLASS_STEP; // bypasses the cache
            let p = unsafe { axle_shared_cache_alloc(big_total) };
            assert!(!p.is_null());
            unsafe { axle_shared_cache_free(p, big_total) };
        })
        .join()
        .unwrap();
    }

    /// The churn steady state: an alloc-then-free loop settles onto a single
    /// recycled block after the first iteration warms the class — the exact
    /// pattern the refcount bench hits, and the whole reason the cache exists.
    #[test]
    fn test_churn_steady_state_reuses_one_block() {
        std::thread::spawn(|| {
            let first = unsafe { axle_shared_cache_alloc(24) };
            unsafe { axle_shared_cache_free(first, 24) };
            // Every subsequent alloc/free turn must hand back the same block:
            // the free pushed it, the next alloc pops it.
            for _ in 0..1000 {
                let p = unsafe { axle_shared_cache_alloc(24) };
                assert_eq!(p, first, "steady-state churn must recycle one block");
                unsafe { axle_shared_cache_free(p, 24) };
            }
        })
        .join()
        .unwrap();
    }

    /// Three distinct size classes churned together each recycle from their own
    /// free-list — a class never serves another class's block, and the three
    /// pools stay independent under interleaving.
    #[test]
    fn test_three_classes_reuse_independently() {
        std::thread::spawn(|| {
            // Totals 24/40/64 → classes 32/48/64, three separate buckets.
            let a0 = unsafe { axle_shared_cache_alloc(24) };
            let b0 = unsafe { axle_shared_cache_alloc(40) };
            let c0 = unsafe { axle_shared_cache_alloc(64) };
            unsafe { axle_shared_cache_free(a0, 24) };
            unsafe { axle_shared_cache_free(b0, 40) };
            unsafe { axle_shared_cache_free(c0, 64) };
            for _ in 0..500 {
                let a = unsafe { axle_shared_cache_alloc(24) };
                let b = unsafe { axle_shared_cache_alloc(40) };
                let c = unsafe { axle_shared_cache_alloc(64) };
                assert_eq!(a, a0, "class 32 recycles its own block");
                assert_eq!(b, b0, "class 48 recycles its own block");
                assert_eq!(c, c0, "class 64 recycles its own block");
                // The three live blocks are mutually distinct storage.
                assert_ne!(a, b);
                assert_ne!(b, c);
                assert_ne!(a, c);
                unsafe { axle_shared_cache_free(a, 24) };
                unsafe { axle_shared_cache_free(b, 40) };
                unsafe { axle_shared_cache_free(c, 64) };
            }
        })
        .join()
        .unwrap();
    }

    /// Exactly `DEPTH_CAP` blocks are pooled: freeing `cap + k` distinct blocks
    /// retains exactly `cap`, and the excess `k` were returned to the allocator
    /// (so the retained head chain is precisely `cap` deep).
    #[test]
    fn test_exactly_cap_blocks_pooled() {
        std::thread::spawn(|| {
            let cap = DEPTH_CAP as usize;
            let extra = 5;
            let mut blocks: Vec<*mut u8> = (0..cap + extra)
                .map(|_| unsafe { axle_shared_cache_alloc(64) })
                .collect();
            for b in &blocks {
                unsafe { axle_shared_cache_free(*b, 64) };
            }
            let idx = class_index(class_bytes(64)).unwrap();
            let depth = CACHE.with(|c| unsafe { (*c.get()).depth[idx] });
            assert_eq!(depth, DEPTH_CAP, "exactly the cap must be retained");
            // Drain the pool for real so the thread leaves no cached blocks.
            let layout = class_layout(class_bytes(64)).unwrap();
            blocks.clear();
            for _ in 0..depth {
                let p = unsafe { axle_shared_cache_alloc(64) };
                unsafe { dealloc(p, layout) };
            }
        })
        .join()
        .unwrap();
    }

    /// The class-boundary totals round-trip: the minimum total (header only),
    /// the largest pooled total, and the first un-pooled total each allocate,
    /// stay `ALIGN`-aligned, and free without crashing.
    #[test]
    fn test_min_max_and_first_unpooled_round_trip() {
        std::thread::spawn(|| {
            for total in [CLASS_STEP, MAX_CACHED_BYTES, MAX_CACHED_BYTES + 1] {
                let p = unsafe { axle_shared_cache_alloc(total) };
                assert!(!p.is_null());
                assert_eq!(p as usize % ALIGN, 0, "total {total} must stay aligned");
                unsafe { axle_shared_cache_free(p, total) };
            }
        })
        .join()
        .unwrap();
    }

    /// A recycled block is fully writable across its whole class span: write a
    /// byte pattern over the rounded `class_bytes`, free, pop the same block
    /// back, and overwrite it — no bounds surprise from the intrusive next-ptr
    /// living in the first word (the reuse invariant at the raw-memory level).
    #[test]
    fn test_recycled_block_writable_over_full_class() {
        std::thread::spawn(|| {
            let total = 40; // class 48
            let span = class_bytes(total);
            let p = unsafe { axle_shared_cache_alloc(total) };
            // SAFETY: `p` owns `span` (>= 48) bytes.
            unsafe { ptr::write_bytes(p, 0xAB, span) };
            unsafe { axle_shared_cache_free(p, total) };
            let q = unsafe { axle_shared_cache_alloc(total) };
            assert_eq!(q, p, "same class pops the freed block");
            // Overwriting the full span (including the word the push scribbled)
            // must be sound — the caller owns every byte once popped.
            // SAFETY: `q` owns `span` bytes.
            unsafe { ptr::write_bytes(q, 0xCD, span) };
            assert_eq!(unsafe { *q }, 0xCD);
            assert_eq!(unsafe { *q.add(span - 1) }, 0xCD);
            unsafe { axle_shared_cache_free(q, total) };
            // Drain so the thread's cache holds nothing at exit.
            let drained = unsafe { axle_shared_cache_alloc(total) };
            unsafe { dealloc(drained, class_layout(span).unwrap()) };
        })
        .join()
        .unwrap();
    }
}
