//! Shared-object memory foundation: the 16-byte header preceding every
//! `Shared<T>` payload, its allocation-layout computation, and the
//! weak-release / free leaves.
//!
//! Single-sourced here so one body serves both the staticlib symbol lld
//! resolves against AND the standalone LLVM-IR blob `build.rs` emits
//! (`rustc --emit=llvm-ir`). `axle_codegen` folds that blob into the user
//! module as `available_externally`, so `axle_shared_free` — called at every
//! `Shared<T>` drop — **inlines** at the call site instead of crossing the
//! opaque `libaxle_runtime.a` boundary. Because both artefacts come from this
//! one body there is no drift: the inlined fast path and the linked fallback
//! are the same code.
//!
//! The module depends only on `std::alloc` + `std::sync::atomic` (no
//! `axle_common`, no `marshal::raise` — the free path never raises), so its
//! IR is a clean leaf whose only external reference is the Rust allocator.
//!
//! `HEADER_SIZE` / `ALIGN` are re-stated as literals (the module must build
//! standalone); `refcount.rs` ties them back to `axle_common::limits` with a
//! `const` assertion so a divergence fails the build.

use std::alloc::{dealloc, Layout};
use std::sync::atomic::{fence, AtomicU32, Ordering};

/// Header size preceding a `Shared<T>` payload, in bytes. Tied to
/// `axle_common::limits::SHARED_HEADER_SIZE` by an assertion in `refcount.rs`.
pub(crate) const HEADER_SIZE: usize = 16;

/// Payload alignment `axle_shared_alloc` guarantees. Tied to
/// `axle_common::limits::SHARED_ALLOC_ALIGN` by an assertion in `refcount.rs`.
pub(crate) const ALIGN: usize = 16;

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

/// Compute the backing-allocation layout for a `user_size`-byte payload,
/// returning `None` when `HEADER_SIZE + user_size` overflows `usize`. A
/// silent wrap would build a tiny `Layout` and corrupt the heap on the
/// matching `dealloc`.
pub(crate) fn layout_for(user_size: usize) -> Option<Layout> {
    let total = HEADER_SIZE.checked_add(user_size)?;
    Layout::from_size_align(total, ALIGN).ok()
}

/// Release one weak reference and free the block when it was the last.
/// Shared by [`axle_shared_free`] (releases the strongs' implicit weak) and
/// `axle_weak_decrement` (releases a `Weak<T>`).
///
/// # Safety
/// `user_ptr` must originate from `axle_shared_alloc` and be non-null.
pub(crate) unsafe fn release_weak(user_ptr: *mut u8) {
    let header = user_ptr.sub(HEADER_SIZE) as *const Header;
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
