#![allow(clippy::not_unsafe_ptr_arg_deref)]
//! FFI (Foreign Function Interface) exports for LLVM codegen.
//!
//! Provides C-compatible exports (`extern "C"`) for core runtime functions.
//! Available to compiled Axle programs via LLVM linker.
//!
//! # Safety
//!
//! These functions take raw pointers as part of the C FFI boundary. The safety invariants
//! are maintained by the Axle compiler, which generates calls to these functions with
//! valid pointers (e.g., string literals for format strings). Callers are responsible
//! for ensuring pointer validity.

use std::ffi::CStr;
// `fmt::Write` (aliased `_` to avoid clashing with the `io::Write`
// below) lets `interpolate_format` render each argument straight into
// the output buffer via `write!`, sparing a `format!` String per slot.
use std::fmt::Write as _;
use std::io::Write;
use std::os::raw::{c_char, c_int};

// ============ System Functions (available to lli) ============

/// __axle_exit(code) - terminate program with exit code
/// (prefixed __axle_ to avoid shadowing C stdlib exit)
#[no_mangle]
pub extern "C" fn __axle_exit(code: i32) -> ! {
    std::process::exit(code)
}

/// sleep(millis) - pause execution for N milliseconds
#[no_mangle]
pub extern "C" fn __axle_sleep(millis: i64) {
    // A negative duration is a no-op, not a ~584-million-year hang from
    // wrapping the sign bit into `u64`.
    std::thread::sleep(std::time::Duration::from_millis(millis.max(0) as u64))
}

/// now() - current time in milliseconds since Unix epoch
#[no_mangle]
pub extern "C" fn __axle_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ============ I/O (printf) ============

/// Decode a C format string pointer to Rust string.
fn decode_format(fmt_ptr: *const c_char) -> Option<std::borrow::Cow<'static, str>> {
    if fmt_ptr.is_null() {
        return None;
    }
    // SAFETY: pointer is non-null and comes from Axle codegen's string literals.
    Some(unsafe { CStr::from_ptr(fmt_ptr).to_string_lossy() })
}

/// Unescape a single escape sequence (backslash + char).
fn unescape_char(byte: u8) -> Option<char> {
    match byte {
        b'n' => Some('\n'),
        b't' => Some('\t'),
        b'r' => Some('\r'),
        _ => None,
    }
}

/// Copy the whole UTF-8 character starting at byte `i` of `fmt` into
/// `output` and return its byte width. The scanner indexes bytes (the
/// `%`/`\` directives are ASCII), but a literal byte may be the lead of a
/// multi-byte sequence: pushing `byte as char` would mojibake every
/// non-ASCII char into Latin-1. `fmt` is a `&str`, so `i` is a char
/// boundary and `chars().next()` yields the full character.
fn push_literal_char(output: &mut String, fmt: &str, i: usize) -> usize {
    let ch = fmt[i..].chars().next().unwrap_or('\u{FFFD}');
    output.push(ch);
    ch.len_utf8()
}

/// Interpolate format string with arguments: replaces %s/%d/%f placeholders and handles escapes.
fn interpolate_format(fmt: &str, args: &[&dyn std::fmt::Display]) -> String {
    // The output is at least the literal run of the format string; sizing
    // to `fmt.len()` up front skips the early reallocations as directives
    // and escapes are appended.
    let mut output = String::with_capacity(fmt.len());
    let bytes = fmt.as_bytes();
    let mut i = 0;
    let mut arg_idx = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b's' | b'd' | b'f' => {
                    if arg_idx < args.len() {
                        // Infallible: `fmt::Write for String` never errors.
                        let _ = write!(output, "{}", args[arg_idx]);
                        arg_idx += 1;
                    }
                    i += 2;
                }
                // C-style length modifiers: `%ld`, `%lld`, `%lf`, …
                // We treat them as the same slot as `%d`/`%f` because
                // Rust's Display already renders the value correctly
                // for whichever width codegen picked.
                b'l' if i + 2 < bytes.len() => {
                    let spec = bytes[i + 2];
                    if matches!(spec, b'd' | b'u' | b'x' | b'f') {
                        if arg_idx < args.len() {
                            output.push_str(&format!("{}", args[arg_idx]));
                            arg_idx += 1;
                        }
                        i += 3;
                    } else {
                        // `%l` not followed by a known spec: literal text.
                        i += push_literal_char(&mut output, fmt, i);
                    }
                }
                b'%' => {
                    output.push('%');
                    i += 2;
                }
                _ => i += push_literal_char(&mut output, fmt, i),
            }
        } else if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if let Some(ch) = unescape_char(bytes[i + 1]) {
                output.push(ch);
                i += 2;
            } else {
                i += push_literal_char(&mut output, fmt, i);
            }
        } else {
            i += push_literal_char(&mut output, fmt, i);
        }
    }

    output
}

/// Write string to stdout and flush.
fn write_stdout(output: &str) -> c_int {
    if std::io::stdout().write_all(output.as_bytes()).is_err() {
        return -1;
    }
    if std::io::stdout().flush().is_err() {
        return -1;
    }
    output.len() as c_int
}

/// Helper: format string with values and write to stdout.
fn format_and_print(fmt: &str, args: &[&dyn std::fmt::Display]) -> c_int {
    let output = interpolate_format(fmt, args);
    write_stdout(&output)
}

/// printf(format, string_arg) - format string with one string argument
#[no_mangle]
pub extern "C" fn axle_printf_s(format: *const c_char, arg: *const c_char) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let arg_str = if arg.is_null() {
        "(null)".to_string()
    } else {
        // SAFETY: arg pointer is either null (checked above) or points to a C string from Axle codegen.
        unsafe { CStr::from_ptr(arg).to_string_lossy().to_string() }
    };
    let args: &[&dyn std::fmt::Display] = &[&arg_str];
    format_and_print(&fmt, args)
}

/// printf(format, int_arg) - format string with one i32 argument
#[no_mangle]
pub extern "C" fn axle_printf_d(format: *const c_char, arg: i32) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_print(&fmt, args)
}

/// printf(format, i64_arg) - format string with one i64 argument
#[no_mangle]
pub extern "C" fn axle_printf_ld(format: *const c_char, arg: i64) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_print(&fmt, args)
}

/// printf(format, float_arg) - format string with one f64 argument
#[no_mangle]
pub extern "C" fn axle_printf_f(format: *const c_char, arg: f64) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_print(&fmt, args)
}

/// printf(format) - format string with no arguments (for things like "\n")
#[no_mangle]
pub extern "C" fn axle_printf_0(format: *const c_char) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[];
    format_and_print(&fmt, args)
}

// ============ libc stdio handles (portable shims) ============
//
// The C `stderr` / `stdout` / `stdin` "handles" are exposed
// differently per platform : POSIX ships them as `extern static
// FILE*`; the MSVC CRT hides them behind the
// `__acrt_iob_func(idx)` accessor since the structs aren't part
// of the ABI. The `libc` crate normalises both forms (function
// on Windows, static on POSIX), but Axle's `@link_name` only
// understands a single linkable symbol — so the cross-platform
// shape can't be expressed directly from `.axle` source.
//
// Solve once at the runtime boundary : three one-line `extern
// "C"` functions whose body picks the right access via `#[cfg]`.
// `axle_runtime/axle/ffi/libc/stdio.axle` binds them as opaque
// `ptr` returns so Axle code can pass the result into libc's
// `fputs` / `fprintf` / `fflush` / `fgets` without any
// per-platform glue of its own.

// MSVC CRT exposes `stdout` / `stderr` / `stdin` via the
// `__acrt_iob_func(idx)` accessor — `stdio.h` defines them as
// `#define stderr (__acrt_iob_func(2))` etc.
#[cfg(windows)]
extern "C" {
    fn __acrt_iob_func(idx: u32) -> *mut libc::FILE;
}

// POSIX exposes `stdout` / `stderr` / `stdin` as `extern FILE*`
// symbols. The `libc` crate stopped re-declaring them in 0.2.186
// (they are `<stdio.h>` macros in C and were never guaranteed to
// link reliably on every libc flavour), so we declare them
// ourselves at the runtime boundary. glibc / musl / macOS-libSystem
// all export the bare names as resolvable globals.
#[cfg(unix)]
extern "C" {
    static stdout: *mut libc::FILE;
    static stderr: *mut libc::FILE;
    static stdin: *mut libc::FILE;
}

/// Portable accessor for libc's `stdout` handle.
///
/// # Safety
/// Returns libc's static `stdout` pointer ; the caller must
/// respect libc threading rules when reading or writing through
/// the returned handle.
#[no_mangle]
pub unsafe extern "C" fn axle_libc_stdout() -> *mut libc::FILE {
    #[cfg(unix)]
    {
        stdout
    }
    #[cfg(windows)]
    {
        __acrt_iob_func(1)
    }
}

/// Portable accessor for libc's `stderr` handle.
///
/// # Safety
/// Returns libc's static `stderr` pointer ; the caller must
/// respect libc threading rules when reading or writing through
/// the returned handle.
#[no_mangle]
pub unsafe extern "C" fn axle_libc_stderr() -> *mut libc::FILE {
    #[cfg(unix)]
    {
        stderr
    }
    #[cfg(windows)]
    {
        __acrt_iob_func(2)
    }
}

/// Portable accessor for libc's `stdin` handle.
///
/// # Safety
/// Returns libc's static `stdin` pointer ; the caller must
/// respect libc threading rules when reading through the
/// returned handle.
#[no_mangle]
pub unsafe extern "C" fn axle_libc_stdin() -> *mut libc::FILE {
    #[cfg(unix)]
    {
        stdin
    }
    #[cfg(windows)]
    {
        __acrt_iob_func(0)
    }
}

// ============ String Conversions ============

/// A heap-allocated string returned from runtime conversion functions.
///
/// The caller (generated Axle code) is responsible for freeing this memory.
/// Matches the { ptr: *mut i8, len: i64 } struct layout expected by codegen.
#[repr(C)]
pub struct StringStruct {
    pub ptr: *mut c_char,
    pub len: i64,
}

/// Thin `String` wrapper over [`write_string_bytes`].
fn write_string_struct(out: *mut StringStruct, s: String) {
    write_string_bytes(out, &s.into_bytes());
}

/// Byte-exact writer for the `sret` output location: copies `bytes`
/// verbatim (no UTF-8 validation / lossy re-encoding) into a fresh
/// `[ i64 len | bytes | NUL ]` allocation, so `axle_string_concat` and the
/// `axle_*_to_string` shims preserve non-UTF-8 content and interior NULs.
/// Out-parameter (not a by-value return) because a by-value
/// `-> StringStruct` uses a hidden `sret` pointer on Windows x64 while
/// axle_codegen declares a plain `{ ptr, i64 }` value-return — the ABI
/// mismatch would segfault the call.
fn write_string_bytes(out: *mut StringStruct, bytes: &[u8]) {
    if out.is_null() {
        return;
    }
    let len = bytes.len() as i64;
    // SAFETY: `out` checked above; `alloc_string` writes the shared
    // `[ i64 len | bytes | NUL ]` layout and returns the data pointer (or
    // null on OOM), released by the codegen-emitted `axle_string_free`.
    unsafe {
        let ptr = crate::marshal::alloc_string(bytes) as *mut c_char;
        if ptr.is_null() {
            *out = StringStruct {
                ptr: std::ptr::null_mut(),
                len: 0,
            };
            return;
        }
        *out = StringStruct { ptr, len };
    }
}

/// string_concat(out, a_ptr, a_len, b_ptr, b_len)
#[no_mangle]
pub extern "C" fn axle_string_concat(
    out: *mut StringStruct,
    a: *const c_char,
    a_len: i64,
    b: *const c_char,
    b_len: i64,
) {
    if a.is_null() || b.is_null() {
        if !out.is_null() {
            // SAFETY: `out` is non-null per the guard above.
            unsafe {
                *out = StringStruct {
                    ptr: std::ptr::null_mut(),
                    len: 0,
                };
            }
        }
        return;
    }
    // A negative length is a corrupt input: clamp to 0 rather than wrap the
    // sign bit into a gigantic `from_raw_parts` span.
    let a_len = a_len.max(0) as usize;
    let b_len = b_len.max(0) as usize;
    // Refuse a combined capacity that overflows `usize` or exceeds the
    // `isize::MAX` ceiling a single allocation/slice may describe; either
    // would under-allocate and let the copies overrun the heap.
    let cap = match a_len
        .checked_add(b_len)
        .filter(|&n| n <= isize::MAX as usize)
    {
        Some(c) => c,
        None => {
            write_string_struct(out, String::new());
            return;
        }
    };
    let mut result = Vec::with_capacity(cap);
    // SAFETY: `a`/`b` are non-null (guarded above); the lengths are clamped
    // non-negative and their sum fits `isize::MAX`, so each `from_raw_parts`
    // describes a valid span.
    unsafe {
        result.extend_from_slice(std::slice::from_raw_parts(a as *const u8, a_len));
        result.extend_from_slice(std::slice::from_raw_parts(b as *const u8, b_len));
    }
    // Byte-exact (a `from_utf8_lossy` round-trip would mangle non-UTF-8).
    write_string_bytes(out, &result);
}

/// i64_to_string(out, v)
#[no_mangle]
pub extern "C" fn axle_i64_to_string(out: *mut StringStruct, v: i64) {
    write_string_struct(out, v.to_string());
}

/// f64_to_string(out, v)
#[no_mangle]
pub extern "C" fn axle_f64_to_string(out: *mut StringStruct, v: f64) {
    write_string_struct(out, v.to_string());
}

/// bool_to_string(out, v)  (0=false, non-zero=true)
#[no_mangle]
pub extern "C" fn axle_bool_to_string(out: *mut StringStruct, v: i32) {
    write_string_struct(
        out,
        if v != 0 {
            "true".to_string()
        } else {
            "false".to_string()
        },
    );
}

/// char_to_string(out, v) — `v` is a Unicode codepoint.
#[no_mangle]
pub extern "C" fn axle_char_to_string(out: *mut StringStruct, v: i32) {
    let ch = char::from_u32(v as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
    write_string_struct(out, ch.to_string());
}

// ============ Memory / Ownership ============
// Real implementations live in axle_runtime::arena and axle_runtime::refcount.
// Re-exported here for documentation coherence.
pub use crate::arena::{axle_arena_allocate, axle_arena_reset};
pub use crate::refcount::{
    axle_refcount_decrement, axle_refcount_increment, axle_shared_alloc, axle_shared_free,
};

// ============ Concurrency ============
// Real implementations live in `crate::thread`. The
// `axle_thread_spawn` / `axle_thread_await` symbols are the uniform ABI
// that `hir_codegen::concurrency` lowers to.
pub use crate::thread::{
    axle_spawn_args_alloc, axle_spawn_args_free, axle_thread_await, axle_thread_spawn,
};

// ============ Exception Handling ============
// `__axle_throw` lives in `crate::exception` (setjmp/longjmp-backed).

#[cfg(test)]
mod tests {
    use super::interpolate_format;

    #[test]
    fn test_printf_preserves_utf8_in_format_literal() {
        // A format literal with multi-byte UTF-8 (é, €, 🦀) must round-trip
        // verbatim — the old byte-by-byte `as char` path re-encoded each
        // continuation byte as a separate Latin-1 codepoint (mojibake).
        let fmt = "café €1 🦀 %s end";
        let out = interpolate_format(fmt, &[&"X"]);
        assert_eq!(out, "café €1 🦀 X end");
    }

    #[test]
    fn test_printf_directives_still_interpolate() {
        // The UTF-8-safe literal copy must not disturb directive handling.
        let out = interpolate_format("%d + %d = %d (%%)", &[&1i32, &2i32, &3i32]);
        assert_eq!(out, "1 + 2 = 3 (%)");
    }

    #[test]
    fn test_printf_escape_and_unknown_percent_l_are_literal() {
        // `\t` unescapes; a bare `%l` with no spec is copied as literal text.
        let out = interpolate_format("a\\tb %lz", &[] as &[&dyn std::fmt::Display]);
        assert_eq!(out, "a\tb %lz");
    }
}
