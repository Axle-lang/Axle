//! The owned-string free leaf, single-sourced for inlining.
//!
//! `axle_string_free` runs at every owned-`string` drop the compiler emits, so
//! like `axle_shared_free` (`mem/shared_obj.rs`) it lives in a self-contained
//! module compiled two ways from one body: as an ordinary submodule of
//! `marshal` (the staticlib symbol lld resolves against) and standalone by
//! `build.rs` to inlinable LLVM IR (one entry of `crate::RUNTIME_NATIVE_IR`).
//! `axle_codegen` folds that IR into the user module as `available_externally`,
//! so the free path inlines at the call site instead of crossing the
//! `libaxle_runtime.a` boundary. Both artefacts come from this one body, so
//! there is no drift.
//!
//! Depends only on the C `free` symbol (declared directly, not via the `libc`
//! crate, so the file compiles standalone — the buffer was `libc::malloc`'d, so
//! `free` is the matching deallocator). `HEADER` / `STATIC_LEN_TAG` are
//! re-stated as literals (the module must build standalone); `marshal/mod.rs`
//! ties them back to `axle_common::limits` with `const` assertions so a
//! divergence fails the build.

use std::os::raw::{c_char, c_void};

extern "C" {
    /// libc `free` — the deallocator matching the `libc::malloc` that
    /// `alloc_string` used. Declared directly (not through the `libc` crate)
    /// so this module compiles standalone into a self-contained IR leaf;
    /// resolved from the C runtime already linked into every Axle binary.
    fn free(ptr: *mut c_void);
}

/// Length-header size preceding a string payload, in bytes. Tied to
/// `axle_common::limits::STRING_HEADER_SIZE` by an assertion in `marshal`.
pub(crate) const HEADER: usize = 8;

/// High-bit tag marking a static-literal buffer (in read-only data, not the
/// libc heap). Tied to `axle_common::limits::STRING_STATIC_LEN_TAG` by an
/// assertion in `marshal`.
pub(crate) const STATIC_LEN_TAG: u64 = 1 << 63;

/// Free a libc-allocated string buffer that crossed the FFI boundary as an
/// owned string. Codegen emits a call at the scope-exit of every binding
/// holding an owned string. `ptr` is null (no-op) or an `alloc_string` data
/// pointer; the libc allocation begins `HEADER` bytes before it.
///
/// # Safety
/// `ptr` is null OR was produced by `alloc_string`, and no other site has
/// freed it since.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub unsafe extern "C" fn axle_string_free(ptr: *const c_char) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: header invariant — the length sits `HEADER` bytes before `ptr`.
    let raw = unsafe { *(ptr.sub(HEADER) as *const i64) };
    // A static-literal buffer lives in read-only data, not the libc heap
    // (`STATIC_LEN_TAG` set): `free` on it is UB — skip it.
    if (raw as u64) & STATIC_LEN_TAG != 0 {
        return;
    }
    // SAFETY: contract — `ptr` is an `alloc_string` data pointer; the libc
    // allocation begins `HEADER` bytes before it.
    free(ptr.sub(HEADER) as *mut c_void);
}
