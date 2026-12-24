//! Shared-object memory foundation: the 16-byte header preceding every
//! `Shared<T>` payload, its allocation-layout computation, the allocation and
//! strong-side free leaves, and two of the three `Weak<T>` lifecycle leaves
//! (downgrade / upgrade).
//!
//! Single-sourced here so one body serves both the staticlib symbol lld
//! resolves against AND the standalone LLVM-IR blob `build.rs` emits
//! (`rustc --emit=llvm-ir`). `axle_codegen` folds that blob into the user
//! module as `available_externally`, so `axle_shared_alloc`,
//! `axle_shared_free`, `axle_shared_dealloc`, `axle_shared_downgrade` and
//! `axle_weak_upgrade` **inline** at their call sites instead of crossing the
//! opaque `libaxle_runtime.a` boundary.
//! Because both artefacts come from this one body there is no drift: the
//! inlined fast path and the linked fallback are the same code.
//!
//! `axle_weak_decrement` (`refcount.rs`) deliberately stays **out** of this
//! leaf: with `debug-assertions=no` (the flag this leaf's standalone build
//! uses) its body reduces to the exact same "null check, tailcall
//! `release_weak`" shape as [`axle_shared_free`]. Folding both in as
//! `available_externally` makes them byte-identical post-optimisation, and
//! at `-O ≥ 2` LLVM's `mergefunc` pass then replaces one with a
//! `GlobalAlias` pointing at the other — which the verifier rejects
//! (`available_externally` is not a definition an alias may target: "Alias
//! must point to a definition"). `axle_weak_decrement` keeps calling the
//! linked staticlib body instead — correct, just not inlined.
//!
//! The module depends only on `core` and on the block cache's C symbols (no
//! `axle_common`, no `marshal::raise` — none of these paths ever raises), so
//! its IR is a clean leaf whose only external references are those symbols.
//! `refcount.rs` re-exports `axle_shared_downgrade` /
//! `axle_weak_upgrade` from here so external callers (codegen's ABI
//! resolver, tests) see no path change.
//!
//! `HEADER_SIZE` / `ALIGN` are re-stated as literals (the module must build
//! standalone); `refcount.rs` ties them back to `axle_common::limits` with a
//! `const` assertion so a divergence fails the build.

use core::alloc::Layout;
use core::ptr;
use core::sync::atomic::{fence, AtomicU32, Ordering};

// The thread-local block cache, referenced by stable `#[no_mangle]` name (like
// `__rust_alloc`) so this standalone-compiled leaf can call across the crate
// boundary where its definitions live. Routing `alloc`/`dealloc` through it
// recycles same-size blocks instead of paying the global allocator per churn.
extern "C" {
    /// Allocate a `total`-byte block base pointer from the thread-local cache
    /// (or the global allocator on a miss); aborts on OOM.
    fn axle_shared_cache_alloc(total: usize) -> *mut u8;
    /// Return a `total`-byte block to the thread-local cache (or the global
    /// allocator when the class is full / un-pooled). No-op on null.
    fn axle_shared_cache_free(base: *mut u8, total: usize);
    /// libc's `abort`, the unrecoverable stop this module's guards take.
    ///
    /// [`crate::halt::abort`] is that same stop everywhere else in the
    /// runtime, and states why it is libc's `abort` rather than
    /// `std::process::abort`. This module cannot call it, and cannot wrap
    /// this declaration in a Rust helper either: it is also compiled
    /// **standalone** into a native-IR leaf (`build.rs`'s
    /// `NATIVE_IR_LEAVES`), where a `crate::` path does not resolve and where
    /// a private Rust `fn` would be emitted into the folded IR under a
    /// crate-hash-mangled name that the staticlib does not define — an
    /// undefined symbol at the *user program's* link, not at this crate's.
    /// So every guard below calls this C symbol directly, exactly as
    /// `axle_shared_cache_alloc` above is reached by its `#[no_mangle]` name.
    #[link_name = "abort"]
    fn libc_abort() -> !;
}

/// Header size preceding a `Shared<T>` payload, in bytes. Tied to
/// `axle_common::limits::SHARED_HEADER_SIZE` by an assertion in `refcount.rs`.
pub(crate) const HEADER_SIZE: usize = 16;

/// Payload alignment `axle_shared_alloc` guarantees. Tied to
/// `axle_common::limits::SHARED_ALLOC_ALIGN` by an assertion in `refcount.rs`.
pub(crate) const ALIGN: usize = 16;

/// Strong count a fresh `Shared<T>` block is initialised to: one owner holds
/// the sole strong reference. A bare literal here (not `axle_common`): this
/// module is the self-contained native-IR leaf, and only the runtime writes an
/// initial count — codegen never observes it. `refcount.rs` ties it to the
/// cross-crate last-drop sentinel with an assertion.
pub(crate) const REFCOUNT_INITIAL_STRONG: u32 = 1;

/// Weak count a fresh block starts at — the implicit weak the strong refs hold
/// collectively (`std::sync::Arc`/`Weak` model); the block is freed only once
/// it reaches 0.
pub(crate) const REFCOUNT_INITIAL_WEAK: u32 = 1;

/// The 16-byte header preceding every shared-object payload:
/// `[ strong: AtomicU32 | weak: AtomicU32 | size: u64 ]`, then the payload.
#[repr(C, align(16))]
pub(crate) struct Header {
    pub(crate) strong: AtomicU32,
    /// Weak count. Starts at 1 (the implicit weak held collectively by the
    /// strong refs); each live `Weak<T>` adds one. The block is freed when
    /// this reaches 0.
    pub(crate) weak: AtomicU32,
    /// User-payload size in bytes, stashed by `axle_shared_alloc` so the
    /// dealloc layout is recomputed without a caller-supplied size.
    pub(crate) size: u64,
}

impl Header {
    /// The header that precedes the payload at `user_ptr`.
    ///
    /// # Safety
    /// `user_ptr` must be a payload pointer returned by `axle_shared_alloc`.
    #[inline(always)]
    pub(crate) unsafe fn of(user_ptr: *const u8) -> *const Header {
        user_ptr.sub(HEADER_SIZE).cast()
    }
}

/// Compute the backing-allocation layout for a `user_size`-byte payload,
/// returning `None` when `HEADER_SIZE + user_size` overflows `usize`. A
/// silent wrap would build a tiny `Layout` and corrupt the heap on the
/// matching `dealloc`.
pub(crate) fn layout_for(user_size: usize) -> Option<Layout> {
    let total = HEADER_SIZE.checked_add(user_size)?;
    Layout::from_size_align(total, ALIGN).ok()
}

/// Allocate a `Shared<T>` block: `[ strong=1 | weak=1 | size ]` header + a
/// `size`-byte payload, returning the **payload** pointer (`base + HEADER_SIZE`).
///
/// An empty payload (a class with no field) is still a block: its handle is
/// counted like any other, and a caller reads the counts without a null guard.
///
/// **Out-of-memory aborts the process** (the cache's `handle_alloc_error`, or
/// libc's `abort` for a size no allocator could satisfy — the same OOM policy as
/// `Box::new` / `Rc::new`), rather than raising a catchable Axle exception.
/// That keeps this a self-contained native-IR leaf (no `marshal::raise`
/// dependency): the hot path is `alloc` plus three stores, so `axle_codegen`
/// folds it in and **inlines** every `share new T()`, and the call site emits
/// no post-alloc `axle_has_exception` poll (the alloc cannot throw). The abort
/// matches the arena's big-alloc failure and the libc-malloc heap tier, and is
/// the price of the inlined fast path.
#[no_mangle]
pub extern "C" fn axle_shared_alloc(size: usize) -> *mut u8 {
    let Some(layout) = layout_for(size) else {
        // `HEADER_SIZE + size` overflowed `usize` — a request no allocator can
        // satisfy. Treat it as OOM (the caller asked for ~usize::MAX bytes).
        // SAFETY: libc's `abort`, which does not return. Not
        // `handle_alloc_error`: this module compiles standalone into an IR
        // leaf, where std's hash-mangled symbol cannot be named.
        unsafe { libc_abort() };
    };
    // The full backing size (header + payload); the cache keys its size class
    // and its eventual `dealloc` layout off exactly this value, so the free
    // side must reconstruct the same `total` (see `release_weak`).
    let total = layout.size();
    // Serve from the thread-local block cache — a free-list pop on a hit, else
    // the global allocator. It aborts on OOM, so the result is never null and
    // the inlined leaf still emits no post-alloc exception poll.
    // SAFETY: `total > 0`; the cache returns an `ALIGN`-aligned block of at
    // least `total` bytes.
    let mem = unsafe { axle_shared_cache_alloc(total) };
    // SAFETY: `mem` points to at least `HEADER_SIZE + size` bytes just served,
    // aligned for `Header`.
    unsafe {
        // One plain write: the block is unpublished, and the caller's publishing
        // store carries its own release/acquire edge.
        ptr::write(
            mem as *mut Header,
            Header {
                strong: AtomicU32::new(REFCOUNT_INITIAL_STRONG),
                weak: AtomicU32::new(REFCOUNT_INITIAL_WEAK),
                size: size as u64,
            },
        );
        mem.add(HEADER_SIZE)
    }
}

/// Release one weak reference and free the block when it was the last.
/// Shared by [`axle_shared_free`] (releases the strongs' implicit weak) and
/// `axle_weak_decrement` (releases a `Weak<T>`).
///
/// A count of exactly one is the caller's own reference and nobody else's, so
/// no other thread can reach the block and the decrement has nothing to
/// coordinate. Nobody can raise it meanwhile: a `Weak` is minted only from a live
/// strong reference, and either the strongs are gone (the strong-drop caller) or
/// this is the last `Weak` and the strongs' implicit weak is already released.
/// The `Acquire` load pairs with the `Release` decrement of whoever brought the
/// count down to one, as the fence on the slow path does.
///
/// # Safety
/// `user_ptr` must originate from `axle_shared_alloc` and be non-null.
pub(crate) unsafe fn release_weak(user_ptr: *mut u8) {
    let header = Header::of(user_ptr);
    if (*header).weak.load(Ordering::Acquire) == 1 {
        let size = (*header).size as usize;
        axle_shared_cache_free(user_ptr.sub(HEADER_SIZE), HEADER_SIZE + size);
        return;
    }
    // `Release` publishes prior writes; the `Acquire` fence on the last weak
    // drop synchronises with every prior release so the dealloc sees a
    // quiescent header (same discipline as `Arc::drop_slow`).
    let prev = (*header).weak.fetch_sub(1, Ordering::Release);
    // In release builds the `debug_assert!` is compiled out, so a double-free
    // that drops the weak count from 0 wraps it to `u32::MAX` and silently
    // revives the block. Abort deterministically instead, mirroring the
    // overflow-abort policy on the increment paths.
    debug_assert!(
        prev != 0,
        "release_weak: weak count was already 0 — double-free on {:p}",
        user_ptr,
    );
    if prev == 0 {
        // SAFETY: libc's `abort`, which does not return.
        unsafe { libc_abort() };
    }
    if prev == 1 {
        fence(Ordering::Acquire);
        let size = (*header).size as usize;
        // Reconstruct the same `total` the allocation used (`size` was stashed
        // by `axle_shared_alloc` from a non-overflowing `layout_for`, so the
        // add cannot overflow) and hand the block back to the thread-local
        // cache — a free-list push, or a `dealloc` when the class is full.
        axle_shared_cache_free(user_ptr.sub(HEADER_SIZE), HEADER_SIZE + size);
    }
}

/// Release the shared object's backing memory **after** its destructor has
/// run. Releases the strong refs' implicit weak reference: the block is freed
/// now when no `Weak<T>` is alive (`weak == 1`), else deferred to the last
/// `axle_weak_decrement`. No-op if `user_ptr` is null.
///
/// Single-sourced here (rather than in `refcount.rs`) so its body is the one
/// the compiler inlines at every `Shared<T>` drop via the merged bitcode.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_shared_free(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_shared_free: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: `user_ptr` originated from `axle_shared_alloc`.
    unsafe { release_weak(user_ptr) }
}

/// Release a shared block **directly**, without touching the weak count —
/// the last-strong-drop free for a program with no `Weak<T>` anywhere.
///
/// Sound only when the whole program is provably `Weak`-free
/// (`HirProgram::program_weak_free`, which codegen reads to pick this over
/// [`axle_shared_free`]): with no `Weak<T>` ever created the weak count is
/// always exactly `1`, so the last strong reference owns the block outright
/// and can return it without the atomic `weak.fetch_sub` + `Acquire` fence
/// [`release_weak`] performs to coordinate with a concurrent `Weak` drop that
/// here cannot exist. The destructor has already run (codegen emits it before
/// this call), so this only returns the storage. No-op if `user_ptr` is null.
///
/// Co-located in this leaf (like [`axle_shared_free`]) so it inlines to a bare
/// `size` load + `dealloc` at the drop site, folding away the weak diamond.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_shared_dealloc(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_shared_dealloc: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: `user_ptr` originated from `axle_shared_alloc`, so the
    // `HEADER_SIZE` header (carrying `size`) precedes it and the block is a
    // single `layout_for(size)` allocation.
    unsafe {
        let header = Header::of(user_ptr);
        let size = (*header).size as usize;
        // Same class reconstruction as `release_weak`: hand the block to the
        // thread-local cache (free-list push, or `dealloc` when full).
        axle_shared_cache_free(user_ptr.sub(HEADER_SIZE), HEADER_SIZE + size);
    }
}

/// `Shared<T>::downgrade()` — create a `Weak<T>` from a live shared handle.
/// Bumps the weak count and returns the same pointer (a `Weak` aliases the
/// block). Caller guarantees the strong count is non-zero (a `Weak` is only
/// taken from a live `Shared`). No-op returns null if `user_ptr` is null.
///
/// Co-located here (rather than `refcount.rs`, which re-exports it) so its
/// body compiles standalone into the same self-contained IR leaf as
/// [`axle_shared_free`] / [`release_weak`]: it operates on the identical
/// `Header` with no additional external dependency, so it rides the existing
/// `runtime_native_alloc.ll` leaf and inlines the same way — no new
/// `build.rs` entry needed.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_shared_downgrade(user_ptr: *mut u8) -> *mut u8 {
    if user_ptr.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `user_ptr` originated from `axle_shared_alloc` (caller
    // guarantees a live `Shared<T>` handle), and `libc_abort` does not return.
    unsafe {
        let header = Header::of(user_ptr);
        let prev = (*header).weak.fetch_add(1, Ordering::Relaxed);
        if prev == u32::MAX {
            libc_abort();
        }
    }
    user_ptr
}

/// `Weak<T>::upgrade()` — recover a `Shared<T>` if the payload is still
/// alive. CAS-bumps the strong count only while it is non-zero; returns the
/// same pointer on success, null when the payload has been dropped. No-op
/// returns null if `user_ptr` is null.
///
/// Co-located here (see [`axle_shared_downgrade`]) — depends on nothing but
/// the `Header` layout already local to this module, so it compiles
/// standalone into the same leaf.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_weak_upgrade(user_ptr: *mut u8) -> *mut u8 {
    if user_ptr.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `user_ptr` originated from `axle_shared_alloc`, and `libc_abort`
    // does not return.
    unsafe {
        let header = Header::of(user_ptr);
        let strong = &(*header).strong;
        let mut cur = strong.load(Ordering::Relaxed);
        loop {
            if cur == 0 {
                return ptr::null_mut();
            }
            let Some(next) = cur.checked_add(1) else {
                libc_abort()
            };
            match strong.compare_exchange_weak(cur, next, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => return user_ptr,
                Err(actual) => cur = actual,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::process::Command;

    use super::*;
    use crate::{halt, refcount};

    #[test]
    fn test_layout_for_includes_header_and_matches_alignment() {
        // The backing allocation must be exactly `HEADER_SIZE + user_size`
        // bytes at `ALIGN`-byte alignment — a smaller layout would corrupt
        // the header on write, a mismatched alignment would misalign every
        // returned user pointer.
        let layout = layout_for(48).expect("48 bytes must not overflow");
        assert_eq!(layout.size(), HEADER_SIZE + 48);
        assert_eq!(layout.align(), ALIGN);
    }

    #[test]
    fn test_shared_alloc_of_an_empty_payload_is_counted_like_any_other() {
        let payload = axle_shared_alloc(0);
        assert!(!payload.is_null());
        // SAFETY: `payload` is live, and a header precedes it.
        let size = unsafe { (*Header::of(payload)).size };
        assert_eq!(size, 0);
        refcount::axle_refcount_increment(payload);
        assert_eq!(refcount::axle_refcount_decrement(payload), 0);
        assert_eq!(refcount::axle_refcount_decrement(payload), 1);
        axle_shared_free(payload);
    }

    #[test]
    fn test_shared_alloc_initialises_the_whole_header() {
        let payload = axle_shared_alloc(40);
        // SAFETY: `payload` is live, and a header precedes it.
        let (strong, weak, size) = unsafe {
            let header = Header::of(payload);
            (
                (*header).strong.load(Ordering::Relaxed),
                (*header).weak.load(Ordering::Relaxed),
                (*header).size,
            )
        };
        axle_shared_dealloc(payload);
        assert_eq!(strong, REFCOUNT_INITIAL_STRONG);
        assert_eq!(weak, REFCOUNT_INITIAL_WEAK);
        assert_eq!(size, 40);
    }

    #[test]
    fn test_layout_for_zero_payload_is_header_only() {
        let layout = layout_for(0).expect("zero payload must not overflow");
        assert_eq!(layout.size(), HEADER_SIZE);
    }

    #[test]
    fn test_layout_for_overflow_returns_none() {
        // An overflow in `HEADER_SIZE + user_size` must surface as `None`, not
        // a wrapped tiny `Layout` that under-allocates and corrupts the heap on
        // the first write past it.
        assert!(layout_for(usize::MAX).is_none());
        assert!(layout_for(usize::MAX - HEADER_SIZE + 1).is_none());
    }

    #[test]
    fn test_layout_for_large_valid_size_below_the_isize_bound() {
        // `Layout::from_size_align` rejects a size rounding past `isize::MAX` on
        // its own; a request well under that bound must still succeed, proving
        // `layout_for` rejects nothing short of a genuine overflow.
        let large = isize::MAX as usize - HEADER_SIZE - ALIGN;
        assert!(layout_for(large).is_some());
    }

    /// A weak-count overflow on `axle_shared_downgrade` (count already at
    /// `u32::MAX`) must abort in *every* build rather than wrap to zero —
    /// a wrap would let the very next weak drop free a block a live
    /// `Weak<T>` still names. Driven in a re-exec of the test binary
    /// because the abort kills the process; a normal child exit would mean
    /// the guard silently passed. Mirrors the strong-side overflow guards
    /// in `refcount.rs`.
    #[test]
    fn test_downgrade_weak_overflow_aborts_in_every_build() {
        const TRIGGER: &str = "AXLE_RT_TEST_DOWNGRADE_OVERFLOW";
        if env::var(TRIGGER).is_ok() {
            let p = refcount::axle_shared_alloc(16);
            // SAFETY: `p` is live; overwrite the header's weak counter to
            // simulate the saturated state without 2^32 real downgrades.
            unsafe {
                let header = Header::of(p);
                (*header).weak.store(u32::MAX, Ordering::Release);
            }
            axle_shared_downgrade(p); // weak u32::MAX → overflow → abort
                                      // Unreachable in a correct build.
            halt::exit(0);
        }
        let exe = env::current_exe().expect("test binary path");
        let status = Command::new(exe)
            .args([
                "--exact",
                "shared_obj::tests::test_downgrade_weak_overflow_aborts_in_every_build",
            ])
            .env(TRIGGER, "1")
            .output()
            .expect("re-exec test binary");
        assert!(
            !status.status.success(),
            "weak-count overflow on downgrade must abort the process, not wrap to zero"
        );
    }
}
