//! The UTF-8 codepoint-count runtime helper.
//!
//! `axle_string_char_count_prefix` backs `String.length` / `indexOf` /
//! `substring`'s character-offset maths — a byte-slice pass every
//! UTF-8-aware stdlib operation reads through. It is an ordinary submodule
//! of `marshal`, resolved out-of-line against the `libaxle_runtime.a`
//! staticlib symbol.
//!
//! Unlike its sibling `byte_at` (a straight-line bounds-checked header
//! read that folds into user code as `available_externally`), this is a
//! **scan loop**: `rustc -O` auto-vectorises it, and the resulting IR
//! carries attributes (`nocreateundeforpoison`, vector-reduce intrinsics)
//! newer than the inkwell-linked LLVM's textual IR parser accepts. It is
//! therefore deliberately kept OUT of `NATIVE_IR_LEAVES` and stays an
//! out-of-line call — the native-IR fold is sound only for small,
//! straight-line leaves.
//!
//! Depends on **no** external symbol beyond its sibling `string_len` leaf
//! (pure header + payload arithmetic). This module is only ever linked as an
//! ordinary `marshal` submodule — never compiled standalone by `build.rs` —
//! so it reuses [`super::string_len`]'s `HEADER` / `STATIC_LEN_TAG` directly
//! instead of restating them.

use std::os::raw::c_char;

use super::string_len::{HEADER, STATIC_LEN_TAG};

/// UTF-8 character count of the byte prefix `[0, byte_end)`: every byte
/// that is not a continuation byte (`0b10xxxxxx`) starts a new character.
/// `byte_end` is clamped to `[0, len]` first, where `len` is the O(1)
/// header length (static-literal tag masked off). Null → 0. The count
/// saturates to `i32::MAX` rather than wrapping for a pathological
/// (> 2 GB) string, mirroring the Axle surface's `i32` character count.
///
/// # Safety
/// `ptr` is null OR a data pointer from `alloc_string` (the only string
/// allocator), so the `i64` header 8 bytes before it is valid and aligned,
/// and the scanned prefix — clamped to the decoded length — stays strictly
/// inside the payload bytes that length promises.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_string_char_count_prefix(ptr: *const c_char, byte_end: i64) -> i32 {
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: header invariant — the `i64` length sits `HEADER` bytes before
    // the data pointer (`alloc_string`; malloc is ≥ 8-aligned).
    let raw = unsafe { *(ptr.sub(HEADER) as *const i64) };
    let len = ((raw as u64) & !STATIC_LEN_TAG).min(isize::MAX as u64);
    let end = (byte_end.max(0) as u64).min(len) as usize;
    let mut count: usize = 0;
    for idx in 0..end {
        // SAFETY: `idx < end <= len`, strictly inside the payload bytes the
        // header promises.
        let byte = unsafe { *(ptr.add(idx) as *const u8) };
        if byte & 0xC0 != 0x80 {
            count += 1;
        }
    }
    count.min(i32::MAX as usize) as i32
}
