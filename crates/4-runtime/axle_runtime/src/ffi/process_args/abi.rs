//! The `extern "C"` surface `std/cli` and `std/sys/process` bind to — a count
//! and an indexed read over [`super`]'s capture.
//!
//! The seam exists because Windows hands a process one UTF-16 command line
//! rather than a vector, and only `GetCommandLineW` reads it without loss: the
//! narrow `GetCommandLineA` is that line rendered through the process ANSI code
//! page, so any argument outside it — a path under an accented user name —
//! comes back mangled. Axle has no UTF-16 marshalling, so the wide entry point
//! cannot be bound from `.axle`, and the split it needs is resolved here. Above
//! it, argument *parsing* is `.axle`.
//!
//! Entry: an index, and a caller-owned out-buffer with its capacity. Exit:
//! both entry points are **total** and neither panics — an unwind at a C-ABI
//! boundary is undefined behaviour (CONV-023). A failure is a sentinel in the
//! return value, and the `.axle` side mirrors the sentinels by name.

// The indexed read below takes a raw pointer because the C ABI it implements
// does; the write is guarded by the null check and the capacity check that
// precede it, and its `SAFETY` note states what the caller must hold.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::ffi::c_char;
use core::ptr;

use axle_common::abi::runtime_ffi_symbol::code;

/// There is no argument at that index — it is negative, or at or past the
/// count.
const ARG_OUT_OF_RANGE: i64 = code::ARG_OUT_OF_RANGE;

/// The argument is longer than the buffer the caller supplied. The one refusal
/// a caller can act on directly: pass a bigger one.
const ARG_DOES_NOT_FIT: i64 = code::ARG_DOES_NOT_FIT;

/// How many arguments this process was started with, `argv[0]` included.
///
/// `0` when the platform declines to say, which is the honest answer rather
/// than a program name this runtime invented.
#[no_mangle]
pub extern "C" fn axle_rt_arg_count() -> i32 {
    i32::try_from(super::all().len()).unwrap_or(i32::MAX)
}

/// Write the argument at `index` into `buf` (at most `cap` bytes, no NUL) and
/// answer the byte length, or one of the negative codes above.
///
/// No NUL is appended: the length is the answer, and the `.axle` caller builds
/// its string from the count. An argument that does not fit is refused rather
/// than cut — a truncated argument still matches a flag name and could be acted
/// on, where a refused one is simply not found.
#[no_mangle]
pub extern "C" fn axle_rt_arg_at(index: i32, buf: *mut c_char, cap: i64) -> i64 {
    let Ok(at) = usize::try_from(index) else {
        return ARG_OUT_OF_RANGE;
    };
    let Some(arg) = super::all().get(at) else {
        return ARG_OUT_OF_RANGE;
    };
    let Ok(capacity) = usize::try_from(cap) else {
        return ARG_DOES_NOT_FIT;
    };
    if buf.is_null() {
        return ARG_DOES_NOT_FIT;
    }
    let bytes = arg.as_bytes();
    if bytes.len() > capacity {
        return ARG_DOES_NOT_FIT;
    }
    // SAFETY: `buf` addresses `capacity` writable bytes by the caller's
    // contract, and `bytes.len()` is inside it by the check above. The regions
    // cannot overlap: `bytes` belongs to this crate's own capture.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), bytes.len()) };
    i64::try_from(bytes.len()).unwrap_or(ARG_DOES_NOT_FIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read argument `index` through the C entry point into `buf`, the way the
    /// `.axle` side drives it — the buffer's own length is the capacity.
    fn arg_at(index: i32, buf: &mut [u8]) -> i64 {
        axle_rt_arg_at(index, buf.as_mut_ptr() as *mut c_char, buf.len() as i64)
    }

    /// Under the test harness the process has a real command line, so index 0
    /// must read back as a non-empty program name through the out-buffer.
    #[test]
    fn test_arg_at_reads_the_program_name_through_the_out_buffer() {
        assert!(axle_rt_arg_count() >= 1);
        let mut buf = [0u8; 1024];
        let len = arg_at(0, &mut buf);
        assert!(len > 0, "argv[0] came back as {len}");
    }

    /// An index outside the vector is a refusal, not a read of whatever lies
    /// past the end.
    #[test]
    fn test_arg_at_refuses_an_index_outside_the_vector() {
        let mut buf = [0u8; 16];
        assert_eq!(arg_at(-1, &mut buf), ARG_OUT_OF_RANGE);
        assert_eq!(arg_at(axle_rt_arg_count(), &mut buf), ARG_OUT_OF_RANGE);
    }

    /// A buffer too small is refused with nothing written, and a null one is a
    /// refusal rather than a crash — these are reached from generated code.
    #[test]
    fn test_arg_at_refuses_a_buffer_that_cannot_hold_the_argument() {
        let mut buf = [0u8; 1];
        assert_eq!(arg_at(0, &mut buf), ARG_DOES_NOT_FIT);
        assert_eq!(buf, [0u8; 1], "a refused read must have written nothing");
        assert_eq!(axle_rt_arg_at(0, ptr::null_mut(), 4096), ARG_DOES_NOT_FIT);
    }
    /// The sentinels **are** the ABI, for the reason
    /// `test_env_codes_are_the_abi` gives: `std/ffi/runtime` mirrors them and
    /// `std/sys/process` branches on the numbers. Literals, not the constants
    /// themselves — naming them would make this agree with any renumbering.
    #[test]
    fn test_arg_codes_are_the_abi() {
        assert_eq!(ARG_OUT_OF_RANGE, -1);
        assert_eq!(ARG_DOES_NOT_FIT, -4);
    }
}
