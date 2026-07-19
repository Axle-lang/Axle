//! The string byte-length leaf, single-sourced for inlining.
//!
//! `axle_string_byte_len` is the O(1) length-header read behind the
//! `String.length` property / `byteAt`, every `HashMap<string, V>` probe, and the `std/io` / `std/text`
//! hot paths — one of the densest runtime call sites in string-heavy code. So
//! like `axle_string_free` (`string_free.rs`) it lives in a self-contained
//! module compiled two ways from one body: as an ordinary submodule of `marshal`
//! (the staticlib symbol lld resolves against) and standalone by `build.rs` to
//! inlinable LLVM IR (one entry of `crate::RUNTIME_NATIVE_IR`).
//! `axle_codegen` folds that IR into the user module as `available_externally`,
//! so the length read inlines to a `load` + mask at the call site instead of
//! crossing the `libaxle_runtime.a` boundary. One body ⇒ no drift.
//!
//! Depends on **no** external symbol (pure header arithmetic) — the cleanest
//! possible leaf. `HEADER` / `STATIC_LEN_TAG` are re-stated as literals (the
//! module must build standalone); `marshal/mod.rs` ties them back to
//! `axle_common::limits` with `const` assertions so a divergence fails the build.

use std::os::raw::c_char;

/// Length-header size preceding a string payload, in bytes. Tied to
/// `axle_common::limits::STRING_HEADER_SIZE` by an assertion in `marshal`.
pub(crate) const HEADER: usize = 8;

/// High-bit tag marking a static-literal buffer (read-only data, not the libc
/// heap). Tied to `axle_common::limits::STRING_STATIC_LEN_TAG` by an assertion
/// in `marshal`.
pub(crate) const STATIC_LEN_TAG: u64 = 1 << 63;

/// Byte length of a string: the O(1) `i64` header load at `ptr - HEADER` with
/// the static-literal tag masked off. Null → 0. Codegen emits a call at
/// the `String.length` property / `byteAt` and every `HashMap<string>` probe; folded as
/// `available_externally`, it inlines to a `load` + `and` at each site.
///
/// The result is clamped to `isize::MAX` (the intrinsic bound of
/// `slice::from_raw_parts`), mirroring [`super::decode_byte_len`]; a corrupt
/// header can still exceed the real allocation — soundness rests on the header
/// being intact, which holds for every well-formed string.
///
/// # Safety
/// `ptr` is null OR a data pointer from `alloc_string` (the only string
/// allocator), so the `i64` header 8 bytes before it is valid and aligned.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_string_byte_len(ptr: *const c_char) -> i64 {
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: header invariant — the `i64` length sits `HEADER` bytes before the
    // data pointer (`alloc_string`; malloc is ≥ 8-aligned).
    let raw = unsafe { *(ptr.sub(HEADER) as *const i64) };
    let len = (raw as u64) & !STATIC_LEN_TAG;
    len.min(isize::MAX as u64) as i64
}
