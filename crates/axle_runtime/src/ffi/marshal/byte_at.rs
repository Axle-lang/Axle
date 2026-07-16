//! The bounds-checked string byte-read leaf, single-sourced for inlining.
//!
//! `axle_string_byte_at` backs `String.byteAt` — the primitive every
//! hand-rolled parser (CSV / JSON / base64 / checksum) scans through — so
//! like `axle_string_byte_len` (`string_len.rs`) it lives in a self-contained
//! module compiled two ways from one body: as an ordinary submodule of
//! `marshal` (the staticlib symbol lld resolves against) and standalone by
//! `build.rs` to inlinable LLVM IR (one entry of `crate::RUNTIME_NATIVE_IR`).
//! `axle_codegen` folds that IR into the user module as `available_externally`,
//! so the bounds check + byte load inlines at the call site instead of
//! crossing the `libaxle_runtime.a` boundary. One body ⇒ no drift.
//!
//! Depends on **no** external symbol (pure header + payload arithmetic) —
//! the cleanest possible leaf. `HEADER` / `STATIC_LEN_TAG` are re-stated as
//! literals (the module must build standalone); `marshal/mod.rs` ties them
//! back to `axle_common::limits` with `const` assertions so a divergence
//! fails the build.

use std::os::raw::c_char;

/// Length-header size preceding a string payload, in bytes. Tied to
/// `axle_common::limits::STRING_HEADER_SIZE` by an assertion in `marshal`.
pub(crate) const HEADER: usize = 8;

/// High-bit tag marking a static-literal buffer (read-only data, not the libc
/// heap). Tied to `axle_common::limits::STRING_STATIC_LEN_TAG` by an assertion
/// in `marshal`.
pub(crate) const STATIC_LEN_TAG: u64 = 1 << 63;

/// Bounds-checked byte read at index `i` of a string: `-1` for a negative
/// `i` or one at or beyond the O(1) header length (static-literal tag
/// masked off), otherwise the byte at `ptr + i` widened to `i32`. Null →
/// `-1`. Distinct from [`super::string_len::axle_string_byte_len`]'s
/// unchecked header read — this is the bounds-checked accessor
/// `String.byteAt` needs, so out-of-range access is a sentinel value, not
/// undefined behavior.
///
/// # Safety
/// `ptr` is null OR a data pointer from `alloc_string` (the only string
/// allocator), so the `i64` header 8 bytes before it is valid and aligned,
/// and — once `i` is checked against the decoded length — `ptr + i` lands
/// strictly inside the payload bytes that length promises.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_string_byte_at(ptr: *const c_char, i: i64) -> i32 {
    if ptr.is_null() || i < 0 {
        return -1;
    }
    // SAFETY: header invariant — the `i64` length sits `HEADER` bytes before
    // the data pointer (`alloc_string`; malloc is ≥ 8-aligned).
    let raw = unsafe { *(ptr.sub(HEADER) as *const i64) };
    let len = ((raw as u64) & !STATIC_LEN_TAG).min(isize::MAX as u64);
    if i as u64 >= len {
        return -1;
    }
    // SAFETY: `i` is non-negative and `(i as u64) < len`, so `ptr + i` lands
    // strictly inside the payload bytes the header promises.
    let byte = unsafe { *(ptr.add(i as usize) as *const u8) };
    byte as i32
}
