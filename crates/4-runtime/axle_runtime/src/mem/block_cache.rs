//! Thread-local size-classed block recycler — the mechanism, without a user.
//!
//! # What it is
//!
//! A churn-heavy program hands the global allocator a stream of same-size
//! `alloc` / `dealloc` pairs — a locked, general-purpose path. This intercepts
//! the pair: a freed block is pushed onto a per-thread, per-size-class LIFO
//! instead of returned to the allocator, and the next allocation of the same
//! class pops it back. A handful of unlocked instructions in place of a
//! `malloc`/`free`.
//!
//! # The reuse invariant
//!
//! A request's total is rounded **up** to the next `STEP` multiple; the rounded
//! value is both the class key and the size actually allocated, so every block
//! in a class is physically the same size and freely interchangeable. Because
//! the allocation always uses the rounded size — never the un-rounded total — a
//! block that once served a 24-byte total can serve a later 32-byte total in
//! the same class.
//!
//! That invariant is also the one way to get this wrong: a block allocated with
//! the *exact* total and then freed into a class that rounds up hands the next
//! caller fewer bytes than its class promises, and the write past the end is a
//! heap overflow, not a failed allocation. **Both ends must go through this
//! cache**, or neither.
//!
//! # Bounded by construction
//!
//! Each class is depth-capped, so a free-heavy phase cannot grow a thread's
//! cache without bound; past the cap a freed block is returned to the allocator.
//! The recycler therefore reduces the *number* of allocator round-trips without
//! raising the program's resident set — which is the whole point of preferring
//! it to a growing pool.
//!
//! The cap bounds one thread. It says nothing about a thread that **ends**, and
//! that is the other half: whatever a dying thread still holds is reachable
//! from nothing afterwards. In a language whose `spawn` is an OS thread, a loop
//! that spawns is then a loop that retains — bounded per thread, unbounded over
//! a program's life. [`BlockCache::drain`] is what closes it, run from the
//! thread-local's own destructor.
//!
//! Having a destructor is not free of consequence: a `thread_local!` whose type
//! needs dropping cannot be reached with `with` during or after its own
//! teardown, and the string pool *is* reached there — the native-throw message
//! buffer releases from its own drop. Both entry points therefore go through
//! `try_with` and fall back to the global allocator, which is sound because the
//! fallback rounds the size exactly as the cache does: a block is the same
//! layout whichever side hands it out.
//!
//! # Parameters, and why they are per-instance
//!
//! `ALIGN` and `STEP` are properties of what a given user stores, not policy:
//! a `Shared<T>` block is 16-byte aligned because its header is, and a string
//! buffer is 8-byte aligned because its length word is. Forcing one instance's
//! granularity on the other would round every 8-byte string to 16 — doubling
//! the waste on the single most common allocation size in the bench set.
//! `DEPTH_CAP` is the opposite: a retention policy, the same for everyone.

use std::alloc::{alloc, dealloc, handle_alloc_error, Layout};
use std::ptr;

/// Maximum blocks retained per class per thread. Bounds a free-heavy phase; past
/// the cap a freed block is returned to the allocator, mirroring the arena
/// freelist's chunk cap. A policy, so it is shared by every instance.
pub(crate) const DEPTH_CAP: u32 = 64;

/// One thread's free-lists: an intrusive LIFO head plus a live depth per class.
///
/// A cached block stores the next block's base pointer in its own first word —
/// the block is dead, so reusing its storage is sound, and it costs no side
/// table. `STEP >= 8` is what makes that word in-bounds for every class.
pub(crate) struct BlockCache<const ALIGN: usize, const STEP: usize, const N: usize> {
    heads: [*mut u8; N],
    depth: [u32; N],
}

impl<const ALIGN: usize, const STEP: usize, const N: usize> BlockCache<ALIGN, STEP, N> {
    /// A cache holding nothing — the `const` initialiser a `thread_local!` needs.
    pub(crate) const EMPTY: Self = Self {
        heads: [ptr::null_mut(); N],
        depth: [0; N],
    };

    /// Return every retained block to the global allocator and reset to empty.
    ///
    /// Run from the thread-local's destructor. Without it the depth cap bounds
    /// what one *live* thread holds and nothing bounds what a program's dead
    /// threads hold between them.
    ///
    /// Idempotent: the heads are nulled and the depths zeroed as the walk goes,
    /// so a second call finds nothing — which is what makes it safe to be both
    /// a destructor and something a test can call.
    pub(crate) fn drain(&mut self) {
        for idx in 0..N {
            let Some(layout) = Self::class_layout((idx + 1) * STEP) else {
                continue;
            };
            let mut cur = std::mem::replace(&mut self.heads[idx], ptr::null_mut());
            self.depth[idx] = 0;
            while !cur.is_null() {
                // SAFETY: `cur` is a cached block of this class — pushed by
                // `free`, which stored the next base in its first word, and
                // allocated with exactly this layout by `try_alloc`. Nothing
                // references it: a block reaches the free-list only once it is
                // dead.
                let next = unsafe { *(cur as *const *mut u8) };
                unsafe { dealloc(cur, layout) };
                cur = next;
            }
        }
    }

    /// Largest total this instance pools. Above it, both ends go straight to the
    /// global allocator.
    pub(crate) const MAX_CACHED_BYTES: usize = N * STEP;

    /// Round `total` up to the next `STEP` multiple — the physical size a class
    /// allocates, and the invariant that makes its blocks interchangeable.
    #[inline]
    pub(crate) const fn class_bytes(total: usize) -> usize {
        (total + (STEP - 1)) & !(STEP - 1)
    }

    /// Zero-based class index for a `class_bytes`-sized block, or `None` when the
    /// size is outside the pooled range and must bypass the cache.
    #[inline]
    pub(crate) const fn class_index(class_bytes: usize) -> Option<usize> {
        if class_bytes == 0 || class_bytes > Self::MAX_CACHED_BYTES {
            return None;
        }
        Some(class_bytes / STEP - 1)
    }

    /// How many blocks this thread currently retains in class `idx`.
    ///
    /// The one observation the cap is testable through: that a free-heavy phase
    /// stops retaining at [`DEPTH_CAP`] is a claim about the resident set, and
    /// a claim about the resident set that nothing can read is not a guard.
    /// Test-only — production code has no business reading a cache's fill.
    #[cfg(test)]
    #[inline]
    pub(crate) fn depth(&self, idx: usize) -> u32 {
        self.depth[idx]
    }

    /// The backing layout for a `class_bytes`-sized block, or `None` when it
    /// cannot form a valid `Layout` (overflow past `isize::MAX`).
    #[inline]
    fn class_layout(class_bytes: usize) -> Option<Layout> {
        Layout::from_size_align(class_bytes, ALIGN).ok()
    }

    /// Take a block of at least `total` bytes — from this thread's free-list
    /// when a matching class is cached, else from the global allocator.
    ///
    /// **Out-of-memory aborts the process** (`handle_alloc_error`), the same
    /// policy as `Rc::new`. `total` must be `> 0`.
    ///
    /// # Safety
    ///
    /// The returned block is uninitialised and owned by the caller, which must
    /// return it through [`Self::free`] with the same `total` (or one rounding
    /// to the same class) so the dealloc layout matches.
    pub(crate) unsafe fn alloc(&mut self, total: usize) -> *mut u8 {
        // SAFETY: the caller's obligations, forwarded verbatim.
        let mem = unsafe { self.try_alloc(total) };
        if mem.is_null() {
            handle_alloc_error(
                Self::class_layout(Self::class_bytes(total)).unwrap_or(Layout::new::<u8>()),
            );
        }
        mem
    }

    /// [`Self::alloc`], but a failed allocation is a **null return** instead of
    /// an abort.
    ///
    /// Two callers want opposite things from an out-of-memory, and neither is
    /// wrong: a `Shared<T>` allocation aborts like `Rc::new`, while a string
    /// buffer's null return is what lets the runtime raise
    /// `IllegalStateException` instead of killing the process. Splitting the
    /// policy from the mechanism is what lets one cache serve both — the
    /// alternative was a second cache that differed in one branch.
    ///
    /// # Safety
    ///
    /// As [`Self::alloc`].
    pub(crate) unsafe fn try_alloc(&mut self, total: usize) -> *mut u8 {
        let class = Self::class_bytes(total);
        let Some(layout) = Self::class_layout(class) else {
            // The rounded size overflowed a valid `Layout` — a request no
            // allocator can satisfy.
            return ptr::null_mut();
        };
        if let Some(idx) = Self::class_index(class) {
            let head = self.heads[idx];
            if !head.is_null() {
                // Pop: the cached block's first word holds the next base
                // pointer. SAFETY: `head` is a live cached block of `class`
                // bytes (>= STEP >= 8), so its first word is in-bounds and was
                // written by a prior push at the same alignment.
                let next = unsafe { *(head as *const *mut u8) };
                self.heads[idx] = next;
                self.depth[idx] -= 1;
                return head;
            }
        }
        // Miss, or an un-pooled large class: fall through to the allocator.
        // SAFETY: `layout` is non-zero (`class >= STEP`) and well-aligned.
        unsafe { alloc(layout) }
    }

    /// Take a block straight from the global allocator, bypassing the cache.
    ///
    /// The fallback for a call that arrives once this thread's cache has been
    /// destroyed. It rounds through [`Self::class_bytes`] exactly as the cache
    /// does, so a block taken here and released through the cache — or the
    /// reverse — is the same layout on both sides. That equality is the whole
    /// safety of having a fallback at all.
    ///
    /// # Safety
    ///
    /// As [`Self::try_alloc`].
    pub(crate) unsafe fn direct_alloc(total: usize) -> *mut u8 {
        match Self::class_layout(Self::class_bytes(total)) {
            // SAFETY: the layout is non-zero (`class >= STEP`) and aligned.
            Some(layout) => unsafe { alloc(layout) },
            None => ptr::null_mut(),
        }
    }

    /// [`Self::direct_alloc`], aborting on out-of-memory — the policy the
    /// `Shared<T>` tier keeps whichever side hands the block out.
    ///
    /// # Safety
    ///
    /// As [`Self::alloc`].
    pub(crate) unsafe fn direct_alloc_or_abort(total: usize) -> *mut u8 {
        // SAFETY: the caller's obligations, forwarded verbatim.
        let mem = unsafe { Self::direct_alloc(total) };
        if mem.is_null() {
            handle_alloc_error(
                Self::class_layout(Self::class_bytes(total)).unwrap_or(Layout::new::<u8>()),
            );
        }
        mem
    }

    /// Return a block straight to the global allocator, bypassing the cache.
    /// A null `base` is a no-op.
    ///
    /// # Safety
    ///
    /// As [`Self::free`].
    pub(crate) unsafe fn direct_free(base: *mut u8, total: usize) {
        if base.is_null() {
            return;
        }
        if let Some(layout) = Self::class_layout(Self::class_bytes(total)) {
            // SAFETY: `base` was allocated with this exact layout — the
            // rounding is identical on both sides.
            unsafe { dealloc(base, layout) };
        }
    }

    /// Return a block to this thread's free-list, or to the global allocator
    /// when its class is full or un-pooled. A null `base` is a no-op.
    ///
    /// # Safety
    ///
    /// `base` must be a live block previously returned by [`Self::alloc`] for a
    /// `total` in the same class, no longer referenced by anyone.
    pub(crate) unsafe fn free(&mut self, base: *mut u8, total: usize) {
        if base.is_null() {
            return;
        }
        let class = Self::class_bytes(total);
        if let Some(idx) = Self::class_index(class) {
            if self.depth[idx] < DEPTH_CAP {
                // Push: stash the current head in the block's first word, then
                // make the block the new head. SAFETY: `base` owns >= `class`
                // (>= STEP >= 8) bytes, so its first word is in-bounds.
                unsafe { *(base as *mut *mut u8) = self.heads[idx] };
                self.heads[idx] = base;
                self.depth[idx] += 1;
                return;
            }
            // Class full: fall through and return the block to the allocator.
        }
        // Un-pooled (large) or over the cap. A missing layout (overflow) is
        // unreachable — `base` was allocated, so its class formed a valid
        // layout — but drop the block rather than risk a bad `dealloc`.
        if let Some(layout) = Self::class_layout(class) {
            // SAFETY: `base` was allocated with this exact layout by
            // `Self::alloc` (identical rounding on both sides).
            unsafe { dealloc(base, layout) };
        }
    }
}

impl<const ALIGN: usize, const STEP: usize, const N: usize> Drop for BlockCache<ALIGN, STEP, N> {
    fn drop(&mut self) {
        self.drain();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two shapes in use: `Shared<T>`'s 16-byte grain and a string buffer's
    /// 8-byte one. Tested together because the parameters are the only thing
    /// separating two instances of one mechanism.
    type Coarse = BlockCache<16, 16, 4>;
    type Fine = BlockCache<8, 8, 4>;

    /// Rounding up to the step is what makes a class's blocks interchangeable;
    /// an exact multiple must not move.
    #[test]
    fn test_class_bytes_rounds_up_to_the_step() {
        assert_eq!(Coarse::class_bytes(16), 16);
        assert_eq!(Coarse::class_bytes(17), 32);
        assert_eq!(Fine::class_bytes(8), 8);
        assert_eq!(Fine::class_bytes(9), 16);
    }

    /// The finer grain is the reason the parameters exist. On the size the
    /// bench set allocates three million times — an 8-byte total — the coarse
    /// step costs twice the memory for the same block.
    #[test]
    fn test_finer_step_halves_the_rounding_waste() {
        assert_eq!(Fine::class_bytes(8), 8);
        assert_eq!(Coarse::class_bytes(8), 16);
        assert_eq!(Fine::class_bytes(24), 24);
        assert_eq!(Coarse::class_bytes(24), 32);
    }

    /// Indices are dense from zero and drop out of range above the pooled
    /// maximum, so an over-large request bypasses the cache instead of
    /// indexing past the array.
    #[test]
    fn test_class_index_is_dense_and_bounded() {
        assert_eq!(Coarse::class_index(16), Some(0));
        assert_eq!(Coarse::class_index(64), Some(3));
        assert_eq!(Coarse::class_index(80), None);
        assert_eq!(Coarse::class_index(0), None);
    }

    /// The point of the whole module: a freed block comes straight back.
    #[test]
    fn test_free_then_alloc_recycles_the_same_block() {
        let mut cache = Coarse::EMPTY;
        // SAFETY: every block below is allocated here, returned here, and
        // never referenced after its `free`.
        unsafe {
            let first = cache.alloc(32);
            cache.free(first, 32);
            assert_eq!(cache.alloc(32), first, "the freed block must be reused");
            cache.free(first, 32);
        }
    }

    /// A block never crosses classes: a 16-byte free must not serve a 32-byte
    /// request, which would hand the caller half the bytes its class promises.
    #[test]
    fn test_alloc_does_not_cross_size_classes() {
        let mut cache = Coarse::EMPTY;
        // SAFETY: as above.
        unsafe {
            let small = cache.alloc(16);
            cache.free(small, 16);
            let large = cache.alloc(32);
            assert_ne!(large, small, "a 16-byte block cannot serve 32 bytes");
            cache.free(large, 32);
            let small_again = cache.alloc(16);
            assert_eq!(small_again, small, "its own class still has it");
            cache.free(small_again, 16);
        }
    }

    /// Past the cap a freed block goes back to the allocator, so a free-heavy
    /// phase cannot grow the thread's resident set without bound.
    #[test]
    fn test_depth_cap_bounds_what_is_retained() {
        let mut cache = Coarse::EMPTY;
        // SAFETY: as above; every block is freed exactly once.
        unsafe {
            let blocks: Vec<*mut u8> = (0..DEPTH_CAP + 8).map(|_| cache.alloc(16)).collect();
            for b in &blocks {
                cache.free(*b, 16);
            }
            assert_eq!(
                cache.depth(0),
                DEPTH_CAP,
                "the class retains exactly its cap"
            );
            for _ in 0..DEPTH_CAP {
                let b = cache.alloc(16);
                cache.free(b, 16);
            }
        }
    }

    /// What a thread still holds when it ends goes back to the allocator.
    ///
    /// The depth cap bounds one *live* thread. A thread that ends holds
    /// whatever it last retained, reachable from nothing — so in a language
    /// whose `spawn` is an OS thread, a loop that spawns was a loop that
    /// retained. The blocks are gone from the free-list afterwards, which a
    /// second drain observes as nothing to do.
    #[test]
    fn test_drain_returns_everything_the_thread_still_held() {
        let mut cache = Coarse::EMPTY;
        // SAFETY: every block is allocated here and freed into the cache once;
        // `drain` is the only thing that releases them.
        unsafe {
            // Allocated first, freed after: taking one at a time would pop
            // back the block just pushed and retain exactly one.
            let blocks: Vec<*mut u8> = (0..3).map(|_| cache.alloc(16)).collect();
            for b in &blocks {
                cache.free(*b, 16);
            }
            assert_eq!(cache.depth(0), 3, "three blocks are retained");
            cache.drain();
            assert_eq!(cache.depth(0), 0, "drain empties the class");
            // Idempotent: a destructor may run after an explicit drain.
            cache.drain();
            // And the cache is usable again — draining is not poisoning.
            let p = cache.alloc(16);
            cache.free(p, 16);
            assert_eq!(cache.depth(0), 1);
            cache.drain();
        }
    }

    /// The fallback both entry points take once their thread-local is gone
    /// hands out the *same* layout the cache would, which is what lets a block
    /// cross between the two paths. A round trip through the direct pair, then
    /// a block taken directly and released into the cache.
    #[test]
    fn test_direct_path_shares_the_cache_layout() {
        let mut cache = Fine::EMPTY;
        // SAFETY: each block is released exactly once, by one path or the
        // other; the classes agree because both round through `class_bytes`.
        unsafe {
            let p = Fine::direct_alloc(9);
            assert!(!p.is_null());
            std::ptr::write_bytes(p, 0xAB, Fine::class_bytes(9));
            Fine::direct_free(p, 9);

            // Taken directly, released into the cache, popped back out.
            let q = Fine::direct_alloc(24);
            cache.free(q, 24);
            assert_eq!(cache.alloc(24), q, "the cache accepts a direct block");
            cache.free(q, 24);
            cache.drain();
        }
    }

    /// A recycled block is writable over its whole class, not merely over the
    /// total that happened to request it — the invariant a mismatched pair of
    /// ends would break, silently, as a heap overflow.
    #[test]
    fn test_recycled_block_is_writable_over_its_full_class() {
        let mut cache = Fine::EMPTY;
        // SAFETY: the block owns `class_bytes(9)` == 16 bytes; the writes below
        // stay inside that, and it is freed once at the end.
        unsafe {
            let b = cache.alloc(9);
            cache.free(b, 9);
            let reused = cache.alloc(16);
            assert_eq!(reused, b);
            std::ptr::write_bytes(reused, 0xAB, Fine::class_bytes(16));
            cache.free(reused, 16);
        }
    }
}
