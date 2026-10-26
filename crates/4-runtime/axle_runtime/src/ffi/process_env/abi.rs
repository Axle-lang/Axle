//! The `extern "C"` surface `std/sys` and `std/env` bind to — four entry
//! points over [`super`]'s policy.
//!
//! The seam exists because Windows keeps its environment as UTF-16 and only
//! the **W** entry points read it without loss: the narrow `getenv` view is the
//! same table rendered through the process ANSI code page, so a value holding
//! any character outside it comes back mangled — a home directory under an
//! accented user name, most commonly. Axle has no UTF-16 marshalling, so a
//! `LPWSTR`-shaped API cannot be bound from `.axle` and the divergence is
//! resolved here instead, in one place, the way the filesystem shims resolve
//! theirs.
//!
//! Entry: NUL-terminated `i8*` names and values, as an Axle `string` crosses.
//! Exit: every entry point is **total** and none panics — an unwind at a C-ABI
//! boundary is undefined behaviour (CONV-023). A failure is a sentinel in the
//! return value, and the `.axle` side mirrors the sentinels by name.

// Every entry point below takes a raw pointer because the C ABI it
// implements does; the dereference is confined to `borrow` and `fill`, whose
// `# Safety` sections state the precondition the ABI places on a caller.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::ffi::{c_char, CStr};
use core::{ptr, str};

use axle_common::abi::runtime_ffi_symbol::code;

use super::WriteRefused;

/// No such variable, or one this runtime cannot render.
///
/// The two collapse deliberately: both leave the caller with no value and no
/// larger buffer to retry with. `axle_rt_env_is_set` is what tells a variable
/// set to the empty string from an absent one.
const ENV_UNSET: i64 = code::ENV_UNSET;

/// The value is longer than the buffer the caller supplied. The one refusal a
/// caller can act on directly: pass a bigger one.
const ENV_DOES_NOT_FIT: i64 = code::ENV_DOES_NOT_FIT;

/// The write succeeded.
const WRITE_OK: i32 = code::ENV_WRITE_OK;

/// A thread has been created, so the window in which a write cannot race a
/// reader has closed. See [`super`]'s header for why that is the seam's
/// soundness argument.
const WRITE_REFUSED_THREADS: i32 = code::ENV_WRITE_REFUSED_THREADS;

/// The name or value is not something the platform can carry — a NUL inside
/// it, text that is not UTF-8, or a null pointer.
const WRITE_REFUSED_MALFORMED: i32 = code::ENV_WRITE_REFUSED_MALFORMED;

/// Borrow a NUL-terminated argument as a `&str`, or `None` when it is null or
/// not UTF-8.
///
/// # Safety
/// `text` is either null or a NUL-terminated string live for this call.
unsafe fn borrow<'a>(text: *const c_char) -> Option<&'a str> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's contract — non-null and NUL-terminated.
    let bytes = unsafe { CStr::from_ptr(text) }.to_bytes();
    str::from_utf8(bytes).ok()
}

/// Copy `value` into the caller's buffer, answering the byte count written.
///
/// No NUL is appended: the length is the answer, and the `.axle` caller builds
/// its string from the count. A value that does not fit is refused rather than
/// cut — a truncated value parses as a different, shorter one and would be
/// acted on.
///
/// # Safety
/// `buf` addresses at least `cap` writable bytes, or `cap` is not positive.
unsafe fn fill(buf: *mut c_char, cap: i64, value: &str) -> i64 {
    let Ok(capacity) = usize::try_from(cap) else {
        return ENV_DOES_NOT_FIT;
    };
    if buf.is_null() {
        return ENV_DOES_NOT_FIT;
    }
    let bytes = value.as_bytes();
    if bytes.len() > capacity {
        return ENV_DOES_NOT_FIT;
    }
    // SAFETY: `buf` addresses `capacity` writable bytes by the caller's
    // contract, and `bytes.len()` is inside it by the check above. The two
    // regions cannot overlap: `bytes` belongs to a value this crate just
    // allocated.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), bytes.len()) };
    i64::try_from(bytes.len()).unwrap_or(ENV_DOES_NOT_FIT)
}

/// The refusal, as the code the `.axle` side reads.
fn write_code(result: Result<(), WriteRefused>) -> i32 {
    match result {
        Ok(()) => WRITE_OK,
        Err(WriteRefused::ThreadsExist) => WRITE_REFUSED_THREADS,
        Err(WriteRefused::EmbeddedNul) => WRITE_REFUSED_MALFORMED,
    }
}

/// Write the value of `name` into `buf` (at most `cap` bytes, no NUL) and
/// answer the byte length, or one of the negative codes above.
#[no_mangle]
pub extern "C" fn axle_rt_env_get(name: *const c_char, buf: *mut c_char, cap: i64) -> i64 {
    // SAFETY: `name` comes from an Axle `string`, which crosses as a
    // NUL-terminated pointer, or is null.
    let Some(name) = (unsafe { borrow(name) }) else {
        return ENV_UNSET;
    };
    let Some(value) = super::get(name) else {
        return ENV_UNSET;
    };
    // SAFETY: `buf` / `cap` are the caller's out-buffer pair; `fill` checks the
    // null pointer and the capacity before writing.
    unsafe { fill(buf, cap, &value) }
}

/// `1` when `name` is set, whatever its value — including the empty string and
/// including a value `axle_rt_env_get` would decline to render. `0` otherwise.
#[no_mangle]
pub extern "C" fn axle_rt_env_is_set(name: *const c_char) -> i32 {
    // SAFETY: as for `axle_rt_env_get`.
    match unsafe { borrow(name) } {
        Some(name) if super::is_set(name) => 1,
        _ => 0,
    }
}

/// Set `name` to `value`. `0` on success, otherwise one of the refusal codes.
#[no_mangle]
pub extern "C" fn axle_rt_env_set(name: *const c_char, value: *const c_char) -> i32 {
    // SAFETY: both come from Axle `string`s, which cross as NUL-terminated
    // pointers, or are null.
    let (Some(name), Some(value)) = (unsafe { borrow(name) }, unsafe { borrow(value) }) else {
        return WRITE_REFUSED_MALFORMED;
    };
    write_code(super::set(name, value))
}

/// Remove `name`. `0` on success — including when it was never set, since the
/// postcondition is "not set" and it already held.
#[no_mangle]
pub extern "C" fn axle_rt_env_unset(name: *const c_char) -> i32 {
    // SAFETY: as for `axle_rt_env_get`.
    let Some(name) = (unsafe { borrow(name) }) else {
        return WRITE_REFUSED_MALFORMED;
    };
    write_code(super::unset(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn_latch::test_override;

    /// Read `name` through the C entry point into `buf`, the way the `.axle`
    /// side drives it — the buffer's own length is the capacity.
    fn env_get(name: &CStr, buf: &mut [u8]) -> i64 {
        axle_rt_env_get(
            name.as_ptr(),
            buf.as_mut_ptr() as *mut c_char,
            buf.len() as i64,
        )
    }

    /// Round-trip through the C surface, exactly as the `.axle` side drives it.
    #[test]
    fn test_entry_points_round_trip_a_value_through_the_out_buffer() {
        let _single = test_override::force(false);
        let name = c"AXLE_RT_ENV_ABI_TEST";
        let value = c"traversed";
        assert_eq!(axle_rt_env_set(name.as_ptr(), value.as_ptr()), WRITE_OK);
        assert_eq!(axle_rt_env_is_set(name.as_ptr()), 1);

        let mut buf = [0u8; 64];
        let len = env_get(name, &mut buf);
        assert_eq!(len, 9);
        assert_eq!(&buf[..9], b"traversed");

        assert_eq!(axle_rt_env_unset(name.as_ptr()), WRITE_OK);
        assert_eq!(axle_rt_env_is_set(name.as_ptr()), 0);
        assert_eq!(env_get(name, &mut buf), ENV_UNSET);
    }

    /// A value that does not fit is refused, not cut: a truncated value parses
    /// as a different, shorter one and would be acted on.
    #[test]
    fn test_get_refuses_a_value_that_does_not_fit_rather_than_cutting_it() {
        let _single = test_override::force(false);
        let name = c"AXLE_RT_ENV_ABI_TEST_LONG";
        let value = c"0123456789";
        assert_eq!(axle_rt_env_set(name.as_ptr(), value.as_ptr()), WRITE_OK);

        let mut buf = [0u8; 4];
        assert_eq!(env_get(name, &mut buf), ENV_DOES_NOT_FIT);
        assert_eq!(buf, [0u8; 4], "a refused read must have written nothing");
        assert_eq!(axle_rt_env_unset(name.as_ptr()), WRITE_OK);
    }

    /// A null pointer is a malformed request, not a crash — the entry points
    /// are reached from generated code and must be total.
    #[test]
    fn test_null_arguments_are_refused_rather_than_dereferenced() {
        let mut buf = [0u8; 8];
        let null = ptr::null();
        assert_eq!(
            axle_rt_env_get(null, buf.as_mut_ptr() as *mut c_char, buf.len() as i64),
            ENV_UNSET
        );
        assert_eq!(axle_rt_env_is_set(null), 0);
        assert_eq!(axle_rt_env_set(null, null), WRITE_REFUSED_MALFORMED);
        assert_eq!(axle_rt_env_unset(null), WRITE_REFUSED_MALFORMED);
    }

    /// The write refusal reaches the C surface as its own code, so the `.axle`
    /// side can raise the exception that names it.
    #[test]
    fn test_write_after_a_thread_exists_reports_its_own_code() {
        let _forced = test_override::force(true);
        let name = c"AXLE_RT_ENV_ABI_TEST_LATCHED";
        assert_eq!(
            axle_rt_env_set(name.as_ptr(), c"x".as_ptr()),
            WRITE_REFUSED_THREADS
        );
        assert_eq!(axle_rt_env_unset(name.as_ptr()), WRITE_REFUSED_THREADS);
    }
    /// The sentinels **are** the ABI: `std/ffi/runtime` mirrors them as
    /// `pub const`s and `std/sys/process` branches on the numbers, so
    /// renumbering one silently turns a refusal into a byte length — `-4` read
    /// as four bytes written.
    ///
    /// Written out as literals, deliberately, the way
    /// `test_path_refusal_codes_are_the_abi` is: a test that named the
    /// constant on both sides would agree with itself after any renumbering,
    /// which is the one thing it exists to catch.
    #[test]
    fn test_env_codes_are_the_abi() {
        assert_eq!(ENV_UNSET, -1);
        assert_eq!(ENV_DOES_NOT_FIT, -4);
        assert_eq!(WRITE_OK, 0);
        assert_eq!(WRITE_REFUSED_THREADS, 1);
        assert_eq!(WRITE_REFUSED_MALFORMED, 2);
    }
}
