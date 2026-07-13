//! Reference-counted heap allocations for `Shared<T>` / `Weak<T>` values.
//!
//! # Memory layout
//!
//! Every shared object is allocated with a 16-byte header **preceding**
//! its user data:
//!
//! ```text
//! bytes  0.. 4  — strong count (AtomicU32)
//! bytes  4.. 8  — weak count   (AtomicU32) — see the Arc model below
//! bytes  8..16  — user-payload size (u64) — written by axle_shared_alloc,
//!                  read on dealloc to recompute the dealloc Layout
//! bytes 16..    — user data
//! ```
//!
//! The counts are `u32`: 4 billion simultaneous references to one object
//! would exhaust memory long before wrapping, and keeping the header at
//! 16 bytes keeps the returned `user_ptr` 16-byte aligned (the payload's
//! required alignment) **at zero ABI cost** — adding `Weak` did not grow
//! the header.
//!
//! `axle_shared_alloc(size)` returns a pointer to the **user data**, not
//! the header. The header pointer is computed by subtracting `HEADER_SIZE`.
//!
//! # The weak model (mirrors `std::sync::Arc` / `Weak`)
//!
//! The strong refs collectively hold **one** implicit weak reference, so
//! `weak` starts at `1`. The payload is dropped (by the compiler-emitted
//! destructor) when the strong count hits zero; the backing **block** is
//! freed only when the weak count hits zero. Concretely:
//!
//! - `axle_refcount_decrement` returns `1` on the last strong drop — the
//!   compiler then runs the destructor and calls `axle_shared_free`.
//! - `axle_shared_free` releases the strongs' implicit weak (decrement +
//!   dealloc-if-zero). With no `Weak` alive (`weak == 1`) this frees the
//!   block immediately — identical to the pre-weak behaviour.
//! - `axle_shared_downgrade` bumps the weak count and returns the same
//!   pointer (a `Weak<T>` aliases the block, never the payload).
//! - `axle_weak_decrement` is the `Weak` drop: decrement + dealloc-if-zero.
//! - `axle_weak_upgrade` CAS-bumps the strong count iff it is still
//!   non-zero (payload alive), else returns null.
//!
//! A reference cycle is broken by making one edge a `Weak<T>`: its block
//! is reclaimed once the strong owners drop, even though the weak edge
//! still names it (a later upgrade then returns null).
//!
//! # Safety
//!
//! All unsafe blocks operate on memory returned by `std::alloc::alloc`
//! whose layout is computed deterministically from `size`. The
//! `user_ptr - HEADER_SIZE` arithmetic is sound as long as the pointer
//! originated from `axle_shared_alloc`.

use axle_common::limits::{SHARED_ALLOC_ALIGN as ALIGN, SHARED_HEADER_SIZE as HEADER_SIZE};
use std::alloc::{alloc, dealloc, Layout};
use std::sync::atomic::{fence, AtomicU32, Ordering};

// `align(N)` cannot take a const, so the literal below must track
// `SHARED_ALLOC_ALIGN`; this ties them so a divergence fails the build.
const _: () = assert!(ALIGN == 16);

#[repr(C, align(16))]
struct Header {
    strong: AtomicU32,
    /// Weak count. Starts at 1 (the implicit weak held collectively by
    /// the strong refs); each live `Weak<T>` adds one. The block is
    /// freed when this reaches 0.
    weak: AtomicU32,
    /// User-payload size in bytes, stashed by `axle_shared_alloc` so the
    /// dealloc layout is recomputed without a caller-supplied size.
    size: u64,
}

/// Compute the backing-allocation layout for a `user_size`-byte payload,
/// returning `None` when `HEADER_SIZE + user_size` overflows `usize`. A
/// silent wrap would build a tiny `Layout` and corrupt the heap on the
/// matching `dealloc`.
fn layout_for(user_size: usize) -> Option<Layout> {
    let total = HEADER_SIZE.checked_add(user_size)?;
    Layout::from_size_align(total, ALIGN).ok()
}

/// Release one weak reference and free the block when it was the last.
/// Shared by `axle_shared_free` (releases the strongs' implicit weak)
/// and `axle_weak_decrement` (releases a `Weak<T>`).
///
/// # Safety
/// `user_ptr` must originate from `axle_shared_alloc` and be non-null.
unsafe fn release_weak(user_ptr: *mut u8) {
    let header = user_ptr.sub(HEADER_SIZE) as *const Header;
    // `Release` publishes prior writes; the `Acquire` fence on the last
    // weak drop synchronises with every prior release so the dealloc
    // sees a quiescent header (same discipline as `Arc::drop_slow`).
    let prev = (*header).weak.fetch_sub(1, Ordering::Release);
    debug_assert!(
        prev != 0,
        "release_weak: weak count was already 0 — double-free on {:p}",
        user_ptr,
    );
    // In release builds the `debug_assert!` is compiled out, so a
    // double-free that drops the weak count from 0 wraps it to `u32::MAX`
    // and silently revives the block — leaking it and arming a later
    // genuine double-free. Abort deterministically instead, mirroring the
    // overflow-abort policy on the increment paths.
    if prev == 0 {
        std::process::abort();
    }
    if prev == 1 {
        fence(Ordering::Acquire);
        let size = (*header).size as usize;
        if let Some(layout) = layout_for(size) {
            dealloc(user_ptr.sub(HEADER_SIZE), layout);
        }
    }
}

/// Allocate `size` bytes for a shared object.
///
/// The returned pointer points to the **user data** area (header hidden
/// before it). The strong count is initialised to 1, the weak count to 1
/// (the implicit weak held by the strong refs). Returns null if
/// `size == 0`.
#[no_mangle]
pub extern "C" fn axle_shared_alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    let Some(layout) = layout_for(size) else {
        // `HEADER_SIZE + size` wrapped — caller asked for ~usize::MAX bytes.
        // Treat as OOM so the call site sees null instead of garbage.
        return std::ptr::null_mut();
    };
    // SAFETY: layout is non-zero and well-aligned.
    let mem = unsafe { alloc(layout) };
    if mem.is_null() {
        // Surface OOM as a catchable Axle exception (matching the
        // graceful path in `marshal::AxleString::from_rust` and the
        // arena allocator) rather than aborting the process.
        crate::marshal::raise(
            axle_common::lang::exception_name::ILLEGAL_STATE,
            "shared_alloc: out of memory",
        );
        return std::ptr::null_mut();
    }
    // SAFETY: `mem` points to `HEADER_SIZE + size` bytes just allocated.
    unsafe {
        let header = mem as *mut Header;
        // `Relaxed`, exactly like `Arc::new`: the object is not yet
        // published, so no other thread can observe these counters before
        // the caller stores the returned pointer somewhere reachable — and
        // that publishing store carries its own release/acquire edge. A
        // `Release` here would order writes against observers that provably
        // cannot exist yet, emitting a barrier for no added guarantee.
        (*header).strong.store(1, Ordering::Relaxed);
        (*header).weak.store(1, Ordering::Relaxed);
        // Stash the user-payload size so the dealloc rebuilds the
        // matching `Layout` without a caller-supplied argument.
        (*header).size = size as u64;
        mem.add(HEADER_SIZE)
    }
}

/// Increment the strong reference count for a shared object.
///
/// No-op if `user_ptr` is null.
// SAFETY rationale: this is an `extern "C"` ABI boundary — Rust cannot
// express `unsafe` to C callers. Null is checked before any dereference;
// the pointer invariant (originates from `axle_shared_alloc`) is upheld
// by the Axle compiler which only emits calls from valid allocation sites.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_refcount_increment(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    // Dev-only: catch a smuggled pointer that doesn't satisfy the
    // 16-byte alignment shared_alloc guarantees. Misaligned atomics
    // aren't UB in Rust but their semantics are platform-dependent.
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_refcount_increment: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: `user_ptr` originates from `axle_shared_alloc`; subtracting
    // HEADER_SIZE yields the header that was initialised there.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        // `Relaxed`, exactly like `std::sync::Arc::clone`: bumping the
        // strong count needs no ordering of its own — the caller already
        // holds a live strong reference (so the block is valid), and the
        // cross-thread happens-before is carried by the final
        // `strong.fetch_sub(Release)` + the `fence(Acquire)` on the last
        // drop below. `AcqRel` here only emits a needless barrier
        // (`ldaxr/stlxr` on AArch64) for no added guarantee.
        let prev = (*header).strong.fetch_add(1, Ordering::Relaxed);
        // Abort-on-overflow, matching `std::sync::Arc::clone`'s policy:
        // a wrap to zero would cause the next decrement to free still-live
        // data. Reaching `u32::MAX` references is unreachable in practice.
        if prev == u32::MAX {
            std::process::abort();
        }
    }
}

/// Decrement the strong reference count for a shared object.
///
/// Returns `1` when the count reached zero (caller must invoke the
/// destructor and then call `axle_shared_free`), `0` otherwise. No-op
/// (returns `0`) if `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_refcount_decrement(user_ptr: *mut u8) -> i32 {
    if user_ptr.is_null() {
        return 0;
    }
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_refcount_decrement: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: same invariant as `axle_refcount_increment`.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        // `Release` on the decrement publishes any writes prior to drop;
        // the matching `Acquire` fence on the last decrement synchronises
        // with every prior `Release` decrement from sibling threads, so
        // the destructor sees the latest payload bytes (the `Arc::drop`
        // pattern).
        let prev = (*header).strong.fetch_sub(1, Ordering::Release);
        debug_assert!(
            prev != 0,
            "axle_refcount_decrement: count was already 0 — double-decrement \
             on {:p}",
            user_ptr,
        );
        // Release builds drop the `debug_assert!`; a decrement past zero
        // would wrap the strong count to `u32::MAX`, reviving freed data
        // and reporting "not last" so the destructor never runs. Abort
        // deterministically, the mirror of the increment overflow guard.
        if prev == 0 {
            std::process::abort();
        }
        if prev == 1 {
            fence(Ordering::Acquire);
            1
        } else {
            0
        }
    }
}

/// Release the shared object's backing memory **after** its destructor
/// has run. Releases the strong refs' implicit weak reference: the block
/// is freed now when no `Weak<T>` is alive (`weak == 1`), else deferred
/// to the last `axle_weak_decrement`. No-op if `user_ptr` is null.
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

/// `Shared<T>::downgrade()` — create a `Weak<T>` from a live shared
/// handle. Bumps the weak count and returns the same pointer (a `Weak`
/// aliases the block). Caller guarantees the strong count is non-zero
/// (a `Weak` is only taken from a live `Shared`). No-op returns null if
/// `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_shared_downgrade(user_ptr: *mut u8) -> *mut u8 {
    if user_ptr.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: live `Shared` invariant; header is valid.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        // `Relaxed` suffices (mirrors `std`'s `Weak` clone): a live
        // strong ref already pins the block, and the weak counter guards
        // no payload — the block's teardown is ordered by the `Release`
        // on the final weak `fetch_sub` + the `Acquire` fence in
        // `release_weak`, not by this increment.
        let prev = (*header).weak.fetch_add(1, Ordering::Relaxed);
        if prev == u32::MAX {
            std::process::abort();
        }
    }
    user_ptr
}

/// `Weak<T>` drop — release one weak reference, freeing the block when it
/// was the last. No-op if `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_weak_decrement(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_weak_decrement: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: `user_ptr` originated from `axle_shared_alloc`.
    unsafe { release_weak(user_ptr) }
}

/// `Weak<T>::upgrade()` — recover a `Shared<T>` if the payload is still
/// alive. CAS-bumps the strong count only while it is non-zero; returns
/// the same pointer on success, null when the payload has been dropped.
/// No-op returns null if `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_weak_upgrade(user_ptr: *mut u8) -> *mut u8 {
    if user_ptr.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the block is kept alive by this weak ref, so the header is
    // valid even after the payload was dropped (strong == 0).
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        let strong = &(*header).strong;
        let mut cur = strong.load(Ordering::Relaxed);
        loop {
            if cur == 0 {
                // Payload already dropped — cannot resurrect.
                return std::ptr::null_mut();
            }
            // Abort-on-overflow, mirroring `axle_refcount_increment` /
            // `axle_shared_downgrade`: a wrap to zero would let the next
            // decrement free still-live data. `u32::MAX` live strong refs is
            // unreachable in practice; the branch is never taken.
            let Some(next) = cur.checked_add(1) else {
                std::process::abort()
            };
            match strong.compare_exchange_weak(cur, next, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => return user_ptr,
                Err(actual) => cur = actual,
            }
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn counts(p: *mut u8) -> (u32, u32) {
        let header = p.sub(HEADER_SIZE) as *const Header;
        (
            (*header).strong.load(Ordering::Acquire),
            (*header).weak.load(Ordering::Acquire),
        )
    }

    #[test]
    fn alloc_initialises_strong_one_weak_one() {
        let p = axle_shared_alloc(64);
        assert!(!p.is_null());
        // SAFETY: p is the user data pointer from axle_shared_alloc.
        assert_eq!(unsafe { counts(p) }, (1, 1));
        axle_shared_free(p);
    }

    #[test]
    fn increment_and_decrement() {
        let p = axle_shared_alloc(32);
        axle_refcount_increment(p);
        assert_eq!(axle_refcount_decrement(p), 0); // 2 → 1
        assert_eq!(axle_refcount_decrement(p), 1); // 1 → 0, drop signal
        axle_shared_free(p);
    }

    #[test]
    fn null_ptr_is_safe() {
        axle_refcount_increment(std::ptr::null_mut());
        assert_eq!(axle_refcount_decrement(std::ptr::null_mut()), 0);
        axle_shared_free(std::ptr::null_mut());
        axle_weak_decrement(std::ptr::null_mut());
        assert!(axle_shared_downgrade(std::ptr::null_mut()).is_null());
        assert!(axle_weak_upgrade(std::ptr::null_mut()).is_null());
    }

    #[test]
    fn zero_size_returns_null() {
        assert!(axle_shared_alloc(0).is_null());
    }

    /// A live `Weak` keeps the block alive past the last strong drop; the
    /// payload is logically dead (upgrade returns null) but the block is
    /// reclaimed only by the final weak drop — no use-after-free, no leak.
    #[test]
    fn weak_keeps_block_then_releases() {
        let p = axle_shared_alloc(32);
        let w = axle_shared_downgrade(p); // weak: 1 → 2
        assert_eq!(unsafe { counts(p) }, (1, 2));
        // Last strong drop: destructor would run, then shared_free.
        assert_eq!(axle_refcount_decrement(p), 1);
        axle_shared_free(p); // releases implicit weak: 2 → 1, block kept
                             // Payload dead → upgrade fails (and must NOT touch freed memory).
        assert!(axle_weak_upgrade(w).is_null());
        // Final weak drop frees the block.
        axle_weak_decrement(w);
    }

    /// Upgrading a `Weak` while a `Shared` is still alive recovers a
    /// usable strong handle.
    #[test]
    fn upgrade_while_live_recovers_shared() {
        let p = axle_shared_alloc(32);
        let w = axle_shared_downgrade(p);
        let up = axle_weak_upgrade(w); // strong: 1 → 2
        assert_eq!(up, p);
        assert_eq!(unsafe { counts(p) }, (2, 2));
        // Drop the two strongs and the original weak.
        assert_eq!(axle_refcount_decrement(up), 0); // 2 → 1
        assert_eq!(axle_refcount_decrement(p), 1); // 1 → 0
        axle_shared_free(p); // weak 2 → 1
        axle_weak_decrement(w); // weak 1 → 0, freed
    }

    /// Without any `Weak`, `shared_free` reclaims the block immediately
    /// (weak 1 → 0) — identical to the pre-weak behaviour.
    #[test]
    fn no_weak_frees_immediately() {
        let p = axle_shared_alloc(16);
        assert_eq!(axle_refcount_decrement(p), 1);
        axle_shared_free(p); // weak 1 → 0 → dealloc
    }

    /// A weak count underflow (an extra `axle_weak_decrement` past zero)
    /// must abort the process in *every* build, not only debug — in
    /// release the `debug_assert!` is gone and the wrap to `u32::MAX`
    /// would silently revive the block. This drives the underflow in a
    /// re-exec of the test binary and asserts the child died abnormally
    /// (a normal exit would mean the guard silently passed).
    #[test]
    fn test_weak_underflow_aborts_in_every_build() {
        const TRIGGER: &str = "AXLE_RT_TEST_WEAK_UNDERFLOW";
        if std::env::var(TRIGGER).is_ok() {
            // Child: keep the block mapped but force its weak count to 0
            // (the state a double-free would leave it in), then run one
            // more `axle_weak_decrement`. The `fetch_sub` from 0 must
            // abort *before* the block is touched — no use-after-free.
            let p = axle_shared_alloc(16);
            // SAFETY: `p` is live; we overwrite the header's weak counter to
            // simulate the post-double-free state without freeing the block.
            unsafe {
                let header = p.sub(HEADER_SIZE) as *const Header;
                (*header).weak.store(0, Ordering::Release);
            }
            axle_weak_decrement(p); // weak 0 → underflow → abort
                                    // Unreachable in a correct build.
            std::process::exit(0);
        }
        let exe = std::env::current_exe().expect("test binary path");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "refcount::tests::test_weak_underflow_aborts_in_every_build",
            ])
            .env(TRIGGER, "1")
            .output()
            .expect("re-exec test binary");
        assert!(
            !status.status.success(),
            "weak-count underflow must abort the process, not return"
        );
    }

    /// A strong-count overflow on `axle_weak_upgrade` (count already at
    /// `u32::MAX`) must abort in *every* build rather than wrap to zero — a
    /// wrap would let the next decrement free still-live data. Mirrors the
    /// increment/downgrade overflow guard. Driven in a re-exec of the test
    /// binary because the abort kills the process; a normal child exit would
    /// mean the guard silently passed.
    #[test]
    fn test_weak_upgrade_overflow_aborts_in_every_build() {
        const TRIGGER: &str = "AXLE_RT_TEST_UPGRADE_OVERFLOW";
        if std::env::var(TRIGGER).is_ok() {
            // Child: keep the block mapped but saturate its strong count to
            // `u32::MAX` (the pre-overflow state) without 2^32 real
            // increments, then upgrade once. The `checked_add` in the CAS
            // loop must abort *before* touching the block.
            let p = axle_shared_alloc(16);
            // SAFETY: `p` is live; overwrite the header's strong counter to
            // simulate the saturated state without extra references.
            unsafe {
                let header = p.sub(HEADER_SIZE) as *const Header;
                (*header).strong.store(u32::MAX, Ordering::Release);
            }
            axle_weak_upgrade(p); // strong u32::MAX → checked_add None → abort
                                  // Unreachable in a correct build.
            std::process::exit(0);
        }
        let exe = std::env::current_exe().expect("test binary path");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "refcount::tests::test_weak_upgrade_overflow_aborts_in_every_build",
            ])
            .env(TRIGGER, "1")
            .output()
            .expect("re-exec test binary");
        assert!(
            !status.status.success(),
            "strong-count overflow on upgrade must abort the process, not wrap"
        );
    }
}
