//! The owned-string free leaf, single-sourced for inlining.
//!
//! `axle_string_free` runs at every owned-`string` drop the compiler emits, so
//! like `axle_shared_free` (`mem/shared/shared_obj.rs`) it lives in a self-contained
//! module compiled two ways from one body: as an ordinary submodule of
//! `marshal` (the staticlib symbol lld resolves against) and standalone by
//! `build.rs` to inlinable LLVM IR (one entry of `crate::RUNTIME_NATIVE_IR`).
//! `axle_codegen` folds that IR into the user module as `available_externally`,
//! so the free path inlines at the call site instead of crossing the
//! `libaxle_runtime.a` boundary. Both artefacts come from this one body, so
//! there is no drift.
//!
//! Depends on exactly one symbol, `axle_string_pool_free` — the release side of
//! the string-buffer recycler, matching the `axle_string_pool_alloc` that every
//! string buffer in the language comes from. It is declared directly rather
//! than reached through the crate for the same reason `free` was: the file must
//! compile standalone, and a crate-local item's symbol is hash-mangled where a
//! `#[no_mangle]` one is not. `HEADER` / `STATIC_LEN_TAG` are re-stated as
//! literals for the same reason; `marshal/mod.rs` ties them back to
//! `axle_common::limits` with `const` assertions so a divergence fails the
//! build.

use std::os::raw::c_char;

extern "C" {
    /// The string-buffer recycler's release, matching the
    /// `axle_string_pool_alloc` that `alloc_string_uninit` and codegen's clone
    /// fast path both use. Declared directly rather than reached through
    /// `crate::string_cache` because this module compiles **standalone** into a
    /// self-contained IR leaf: a crate-local `thread_local!` has a
    /// hash-mangled symbol the standalone build cannot name, whereas a
    /// `#[no_mangle]` one resolves against the staticlib the same way `free`
    /// did. The `total` handed back is the `HEADER + len + 1` the allocation
    /// used, recovered from the length header this call is about to release —
    /// both ends therefore key the same size class.
    fn axle_string_pool_free(base: *mut u8, total: usize);
}

/// Length-header size preceding a string payload, in bytes. Tied to
/// `axle_common::limits::STRING_HEADER_SIZE` by an assertion in `marshal`.
pub(crate) const HEADER: usize = 8;

/// Bytes a string buffer costs beyond its payload: the header in front of it
/// and the trailing NUL behind it. This total is the recycler's size class, so
/// it must be the one the allocation used — tied to
/// `axle_common::limits::STRING_ALLOC_OVERHEAD_BYTES` by an assertion in
/// `marshal`, and restated as a literal here for the reason `HEADER` is.
pub(crate) const ALLOC_OVERHEAD: usize = HEADER + 1;

/// High-bit tag marking a static-literal buffer (in read-only data, not the
/// libc heap). Tied to `axle_common::limits::STRING_STATIC_LEN_TAG` by an
/// assertion in `marshal`.
pub(crate) const STATIC_LEN_TAG: u64 = 1 << 63;

/// Release a string buffer that crossed the FFI boundary as an owned string.
/// Codegen emits a call at the scope-exit of every binding holding an owned
/// string. `ptr` is null (no-op) or an `alloc_string` data pointer; the
/// allocation begins `HEADER` bytes before it.
///
/// The buffer goes back to the thread's string-buffer recycler rather than to
/// the allocator. The size class is keyed on `HEADER + len + 1` — the same
/// total the allocation used, recomputed here from the length header, which is
/// why this path can pool at all: it is the one deallocator in the language
/// that already knows the size of what it releases.
///
/// # Safety
/// `ptr` is null OR was produced by `alloc_string`, and no other site has
/// freed it since.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub unsafe extern "C" fn axle_string_free(ptr: *const c_char) {
    // SAFETY: forwarded contract — `ptr` is null or an owned-string data pointer.
    if let Some(block) = unsafe { PoolBlock::behind(ptr) } {
        // SAFETY: `block` spans the exact total `alloc_string_uninit` (or
        // codegen's clone fast path) requested from the pool.
        unsafe { axle_string_pool_free(block.base, block.total) };
    }
}

/// The recycler block behind an owned string: where it begins and the size
/// class it was taken from. The one reading of the header, shared by the free
/// above and by the allocation counter's stand-in, so the two release exactly
/// the same blocks.
pub(crate) struct PoolBlock {
    /// First byte of the allocation, the length header.
    pub(crate) base: *mut u8,
    /// `HEADER + len + 1`, the total the allocation requested.
    pub(crate) total: usize,
}

impl PoolBlock {
    /// The block behind `ptr`, or `None` where releasing frees nothing: a null
    /// pointer, or a static literal (`STATIC_LEN_TAG` set), which lives in
    /// read-only data and never came from the pool.
    ///
    /// # Safety
    /// `ptr` is null or an owned-string data pointer, as for `axle_string_free`.
    pub(crate) unsafe fn behind(ptr: *const c_char) -> Option<PoolBlock> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: header invariant — the length sits `HEADER` bytes before `ptr`.
        let raw = unsafe { *(ptr.sub(HEADER) as *const i64) };
        if (raw as u64) & STATIC_LEN_TAG != 0 {
            return None;
        }
        // The tag bit is clear, so the length is below `2^63` and adding the
        // overhead cannot wrap.
        Some(PoolBlock {
            // SAFETY: the allocation begins `HEADER` bytes before `ptr`.
            base: unsafe { ptr.sub(HEADER) } as *mut u8,
            total: raw as usize + ALLOC_OVERHEAD,
        })
    }
}
