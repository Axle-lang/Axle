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

use crate::shared_obj::{release_weak, Header, ALIGN, HEADER_SIZE, REFCOUNT_INITIAL_STRONG};
use axle_common::limits::REFCOUNT_LAST_DROP;
use std::sync::atomic::{fence, Ordering};

// The last strong drop happens exactly when the single remaining owner (the
// `REFCOUNT_INITIAL_STRONG` state) decrements — so the shared last-drop sentinel
// *is* that initial single-owner count. Tie them so a change to either flags the
// other, across the crate boundary.
const _: () = assert!(REFCOUNT_LAST_DROP == REFCOUNT_INITIAL_STRONG);

// `Header` / `layout_for` / `release_weak` / `axle_shared_free` and two of
// the three `Weak<T>` lifecycle fns live in `shared_obj` so one body serves
// both the staticlib symbol and the inlinable bitcode `axle_codegen` folds
// into user code. `shared_obj` re-states `HEADER_SIZE` / `ALIGN` as literals
// (it must build standalone); the asserts here tie them back to the
// canonical limits so a divergence fails the build.
const _: () = assert!(HEADER_SIZE == axle_common::limits::SHARED_HEADER_SIZE);
const _: () = assert!(ALIGN == axle_common::limits::SHARED_ALLOC_ALIGN);

// The `Header` field layout is the same convention codegen addresses through
// `axle_common::limits::SHARED_{STRONG,WEAK,SIZE}_OFFSET` (user-pointer-relative,
// so subtract the strong offset to get the header-relative one). Tie the Rust
// struct's field offsets to those constants field-by-field: reordering a
// `Header` field, or changing the codegen offset, fails the build here instead
// of silently addressing the wrong counter.
const _: () = {
    use axle_common::limits::{SHARED_SIZE_OFFSET, SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET};
    // `strong` is the first field, so its header-relative offset is 0 — the
    // `SHARED_STRONG_OFFSET` datum is exactly `-HEADER_SIZE` (user-pointer
    // relative), the anchor the other two are measured against.
    assert!(std::mem::offset_of!(Header, strong) == 0);
    assert!(std::mem::offset_of!(Header, weak) as i64 == SHARED_WEAK_OFFSET - SHARED_STRONG_OFFSET);
    assert!(std::mem::offset_of!(Header, size) as i64 == SHARED_SIZE_OFFSET - SHARED_STRONG_OFFSET);
};

// Re-exported so `axle_runtime::refcount::axle_shared_{alloc,free}` /
// `axle_shared_downgrade` / `axle_weak_upgrade` keep resolving: every caller
// still names them here, but each body is single-sourced next door in
// `shared_obj` so it rides the same self-contained IR leaf `build.rs`
// compiles to `runtime_native_alloc.ll` for `axle_codegen`'s
// `available_externally` fold — so `new shared T()` inlines its allocation.
// `axle_weak_decrement` is defined in this file instead — see `shared_obj`'s
// module doc for why it deliberately stays out of that leaf (a
// `mergefunc`/`available_externally` alias collision with `axle_shared_free`
// at `-O ≥ 2`).
pub use crate::shared_obj::{
    axle_shared_alloc, axle_shared_dealloc, axle_shared_downgrade, axle_shared_free,
    axle_weak_upgrade,
};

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
        if prev == REFCOUNT_LAST_DROP {
            fence(Ordering::Acquire);
            REFCOUNT_LAST_DROP as i32
        } else {
            0
        }
    }
}

/// `Weak<T>` drop — release one weak reference, freeing the block when it
/// was the last. No-op if `user_ptr` is null.
///
/// Kept here rather than folded into the `shared_obj` native-IR leaf: with
/// debug assertions stripped (the leaf's standalone build flags) this body
/// is byte-identical to [`axle_shared_free`]'s, and folding both in as
/// `available_externally` lets `-O ≥ 2`'s `mergefunc` pass try to replace
/// one with a `GlobalAlias` pointing at the other — invalid IR
/// (`available_externally` is not an alias-able definition). Staying a
/// plain staticlib symbol keeps the call correct, just not inlined; see
/// `shared_obj`'s module doc for the full account.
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

    /// The literal behavioural contract: after N retains followed by N
    /// releases, the object's destructor fires exactly once — signalled by
    /// exactly one `axle_refcount_decrement` call returning `1` (the
    /// caller's cue to run the destructor and free the block) — AND that
    /// signal must land on the *last* of the N releases, not an earlier
    /// one. Checking only the total count of `1`s is not enough: an
    /// off-by-one in the trigger condition (firing when the count drops to
    /// 2 instead of 0) still produces exactly one `1` overall, just at the
    /// wrong release — signalling "free me" while another live reference
    /// still holds the object, an early free / use-after-free bug that a
    /// bare count check would miss entirely. Every release before the last
    /// must return `0`.
    #[test]
    fn test_n_retains_then_n_releases_frees_exactly_once() {
        const N: u32 = 6;
        let p = axle_shared_alloc(48);
        // Object starts at strong=1; N-1 extra retains bring it to N.
        for _ in 0..N - 1 {
            axle_refcount_increment(p);
        }
        assert_eq!(unsafe { counts(p) }.0, N);

        let mut free_signal_at: Option<u32> = None;
        for i in 0..N {
            let signalled = axle_refcount_decrement(p) == 1;
            if i + 1 < N {
                assert!(
                    !signalled,
                    "release {} of {N} must not signal free — {} live reference(s) remain",
                    i + 1,
                    N - i - 1
                );
            } else if signalled {
                free_signal_at = Some(i);
            }
        }
        assert_eq!(
            free_signal_at,
            Some(N - 1),
            "the free signal must land on exactly the Nth (final) release"
        );
        axle_shared_free(p);
    }

    /// A strong-count underflow (a release with no matching retain, i.e. a
    /// double-decrement past zero) must abort the process in *every*
    /// build, not only debug — in release the `debug_assert!` compiles
    /// out, so a wrap to `u32::MAX` would silently revive the block for a
    /// stale reference to keep using. Driven in a re-exec of the test
    /// binary because the abort kills the process; a normal child exit
    /// would mean the guard silently passed. Mirrors the weak-underflow /
    /// upgrade-overflow abort tests below for the strong-count path.
    #[test]
    fn test_strong_decrement_underflow_aborts_in_every_build() {
        const TRIGGER: &str = "AXLE_RT_TEST_STRONG_UNDERFLOW";
        if std::env::var(TRIGGER).is_ok() {
            // Child: keep the block mapped but force its strong count to 0
            // (the state an extra decrement would leave it in), then run
            // one more `axle_refcount_decrement`. The `fetch_sub` from 0
            // must abort *before* returning a bogus "free me" signal.
            let p = axle_shared_alloc(16);
            // SAFETY: `p` is live; we overwrite the header's strong counter
            // to simulate the post-double-free state without actually
            // freeing the block.
            unsafe {
                let header = p.sub(HEADER_SIZE) as *const Header;
                (*header).strong.store(0, Ordering::Release);
            }
            axle_refcount_decrement(p); // strong 0 → underflow → abort
                                        // Unreachable in a correct build.
            std::process::exit(0);
        }
        let exe = std::env::current_exe().expect("test binary path");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "refcount::tests::test_strong_decrement_underflow_aborts_in_every_build",
            ])
            .env(TRIGGER, "1")
            .output()
            .expect("re-exec test binary");
        assert!(
            !status.status.success(),
            "strong-count underflow must abort the process, not return a free signal"
        );
    }

    /// A strong-count overflow on `axle_refcount_increment` (count already
    /// at `u32::MAX`) must abort in *every* build rather than wrap to
    /// zero — a wrap would let the very next decrement free still-live
    /// data out from under every other live reference. Driven in a
    /// re-exec for the same reason as the sibling abort tests: the abort
    /// kills the process.
    #[test]
    fn test_strong_increment_overflow_aborts_in_every_build() {
        const TRIGGER: &str = "AXLE_RT_TEST_STRONG_INCREMENT_OVERFLOW";
        if std::env::var(TRIGGER).is_ok() {
            let p = axle_shared_alloc(16);
            // SAFETY: `p` is live; overwrite the header's strong counter to
            // simulate the saturated state without 2^32 real increments.
            unsafe {
                let header = p.sub(HEADER_SIZE) as *const Header;
                (*header).strong.store(u32::MAX, Ordering::Release);
            }
            axle_refcount_increment(p); // strong u32::MAX → overflow → abort
                                        // Unreachable in a correct build.
            std::process::exit(0);
        }
        let exe = std::env::current_exe().expect("test binary path");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "refcount::tests::test_strong_increment_overflow_aborts_in_every_build",
            ])
            .env(TRIGGER, "1")
            .output()
            .expect("re-exec test binary");
        assert!(
            !status.status.success(),
            "strong-count overflow must abort the process, not wrap to zero"
        );
    }

    /// The load-bearing reuse invariant: a block returned to the thread-local
    /// cache and handed back by the next same-size `axle_shared_alloc` must come
    /// back with a **fresh** header (`strong = 1`, `weak = 1`) and its stashed
    /// `size`, not the stale counts the cache scribbled its intrusive next-ptr
    /// over. A missing re-init would resurrect a dead object's counters — the
    /// exact bug routing through the cache could introduce. Run on a dedicated
    /// thread so the per-thread cache starts empty and the recycle is
    /// deterministic.
    #[test]
    fn test_freed_block_recycled_with_fresh_header() {
        std::thread::spawn(|| {
            let p1 = axle_shared_alloc(32);
            assert_eq!(unsafe { counts(p1) }, (1, 1));
            // Last strong drop → free → the block is pushed onto the cache.
            assert_eq!(axle_refcount_decrement(p1), 1);
            axle_shared_free(p1);
            // Same-size alloc must pop that very block back...
            let p2 = axle_shared_alloc(32);
            assert_eq!(p2, p1, "same-size alloc must recycle the freed block");
            // ...with a header re-initialised from scratch, not the stale
            // (0-strong, cache-next-ptr) bytes the free left behind.
            assert_eq!(
                unsafe { counts(p2) },
                (1, 1),
                "a recycled block must be handed back with a fresh strong/weak header"
            );
            assert_eq!(axle_refcount_decrement(p2), 1);
            axle_shared_free(p2);
        })
        .join()
        .unwrap();
    }

    /// Churn integrity through the public API: many alloc → write payload →
    /// read-back → free cycles, each with a distinct value. Because the cache
    /// recycles the same storage, a stale-block or cross-write bug would surface
    /// as a read that does not match the value just written. The payload lives
    /// past the 16-byte header, disjoint from the strong/weak/size fields and
    /// from the first-word next-ptr the cache stashes, so every read must equal
    /// its write. Run on a dedicated thread for a clean starting cache.
    #[test]
    fn test_shared_alloc_free_churn_keeps_payload_intact() {
        std::thread::spawn(|| {
            for i in 0..10_000u64 {
                // 8-byte payload; the user pointer addresses it directly.
                let p = axle_shared_alloc(8);
                assert!(!p.is_null());
                let payload = p as *mut u64;
                let value = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                // SAFETY: `p` owns an 8-byte, 16-aligned payload.
                unsafe { payload.write(value) };
                assert_eq!(
                    unsafe { payload.read() },
                    value,
                    "recycled block payload must hold exactly what was just written"
                );
                assert_eq!(unsafe { counts(p) }, (1, 1));
                assert_eq!(axle_refcount_decrement(p), 1);
                axle_shared_free(p);
            }
        })
        .join()
        .unwrap();
    }

    /// Interleaved multi-size churn: two size classes allocated and freed in
    /// lock-step through the public API must never cross — each read-back
    /// matches its own class's write, proving a class-A alloc never pops a
    /// class-B block (which would under- or over-lay the payload).
    #[test]
    fn test_shared_two_sizes_interleaved_no_cross_class() {
        std::thread::spawn(|| {
            for i in 0..5_000u64 {
                let small = axle_shared_alloc(8); // total 24 → class 32
                let big = axle_shared_alloc(56); // total 72 → class 80
                assert_ne!(small, big, "distinct live allocations");
                let sv = i | 0x1000_0000_0000_0000;
                let bv = i | 0x2000_0000_0000_0000;
                // SAFETY: both own >= 8-byte payloads.
                unsafe { (small as *mut u64).write(sv) };
                unsafe { (big as *mut u64).write(bv) };
                assert_eq!(unsafe { (small as *mut u64).read() }, sv);
                assert_eq!(unsafe { (big as *mut u64).read() }, bv);
                assert_eq!(axle_refcount_decrement(small), 1);
                axle_shared_free(small);
                assert_eq!(axle_refcount_decrement(big), 1);
                axle_shared_free(big);
            }
        })
        .join()
        .unwrap();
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
