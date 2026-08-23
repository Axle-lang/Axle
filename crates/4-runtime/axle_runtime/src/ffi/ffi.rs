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
///
/// The single point every compiled program leaves through, which is what makes
/// it the place the allocation tally is written from. `report` reads one
/// counter and returns when nothing was counted, so an ordinary build pays a
/// relaxed load once, at exit.
#[no_mangle]
pub extern "C" fn __axle_exit(code: i32) -> ! {
    crate::alloc_stats::report();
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
                            // Infallible: `fmt::Write for String` never errors.
                            let _ = write!(output, "{}", args[arg_idx]);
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

/// printf(format, u64_arg) - format string with one u64 argument.
///
/// The unsigned twin of [`axle_printf_ld`]. Codegen hands both the same 64
/// bits; the difference is the type this signature reads them as, and so which
/// `Display` renders them. Without it a `u64` above `i64::MAX` prints negative.
#[no_mangle]
pub extern "C" fn axle_printf_lu(format: *const c_char, arg: u64) -> c_int {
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

// ============ I/O (eprintf) — the stderr twin of the family above ========
//
// `eprint(...)` / `eprintln(...)` route here instead of `axle_printf_*`. The
// only difference from the stdout family is the stream `write!` targets;
// the format-string handling is the same `interpolate_format` both share.

/// Write string to stderr. Unlike [`write_stdout`], no explicit `flush()`
/// call: `Stderr` is unbuffered — each `write_all` already reaches the OS.
fn write_stderr(output: &str) -> c_int {
    if std::io::stderr().write_all(output.as_bytes()).is_err() {
        return -1;
    }
    output.len() as c_int
}

/// Helper: format string with values and write to stderr.
fn format_and_eprint(fmt: &str, args: &[&dyn std::fmt::Display]) -> c_int {
    let output = interpolate_format(fmt, args);
    write_stderr(&output)
}

/// eprintf(format, string_arg) - format string with one string argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_s(format: *const c_char, arg: *const c_char) -> c_int {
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
    format_and_eprint(&fmt, args)
}

/// eprintf(format, int_arg) - format string with one i32 argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_d(format: *const c_char, arg: i32) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_eprint(&fmt, args)
}

/// eprintf(format, i64_arg) - format string with one i64 argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_ld(format: *const c_char, arg: i64) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_eprint(&fmt, args)
}

/// eprintf(format, u64_arg) - format string with one u64 argument, to stderr.
/// The unsigned twin of [`axle_eprintf_ld`], mirroring [`axle_printf_lu`].
#[no_mangle]
pub extern "C" fn axle_eprintf_lu(format: *const c_char, arg: u64) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_eprint(&fmt, args)
}

/// eprintf(format, float_arg) - format string with one f64 argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_f(format: *const c_char, arg: f64) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_eprint(&fmt, args)
}

/// eprintf(format) - format string with no arguments, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_0(format: *const c_char) -> c_int {
    let fmt = match decode_format(format) {
        Some(s) => s,
        None => return -1,
    };
    let args: &[&dyn std::fmt::Display] = &[];
    format_and_eprint(&fmt, args)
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
    use super::*;
    use std::ffi::CString;
    use std::time::Instant;

    #[test]
    fn test_sleep_zero_millis_returns_almost_immediately() {
        let start = Instant::now();
        __axle_sleep(0);
        assert!(
            start.elapsed() < std::time::Duration::from_millis(200),
            "a zero-duration sleep must not block noticeably"
        );
    }

    #[test]
    fn test_sleep_negative_millis_is_a_noop_not_a_multi_year_hang() {
        // A naive `as u64` cast on a negative value would wrap into a
        // multi-million-year duration; `.max(0)` must clamp it to zero.
        let start = Instant::now();
        __axle_sleep(-500);
        assert!(
            start.elapsed() < std::time::Duration::from_millis(200),
            "a negative-duration sleep must be a no-op, not hang"
        );
    }

    #[test]
    fn test_now_returns_plausible_and_nondecreasing_epoch_millis() {
        let first = __axle_now();
        // Sanity floor: any correct clock reading is after 2023-01-01
        // (1_672_531_200_000 ms since epoch) — catches a broken clock
        // source silently returning 0 or a bogus small value instead of
        // an error.
        assert!(first > 1_672_531_200_000, "implausible epoch ms: {first}");
        let second = __axle_now();
        assert!(
            second >= first,
            "clock must not go backwards: {second} < {first}"
        );
    }

    #[test]
    fn test_decode_format_null_pointer_returns_none() {
        assert!(decode_format(std::ptr::null()).is_none());
    }

    #[test]
    fn test_decode_format_valid_utf8_round_trips() {
        let c = CString::new("hello %s").expect("no interior NUL");
        let decoded = decode_format(c.as_ptr()).expect("non-null pointer must decode");
        assert_eq!(decoded, "hello %s");
    }

    #[test]
    fn test_axle_printf_s_null_format_returns_negative_one() {
        let arg = CString::new("x").expect("no interior NUL");
        assert_eq!(axle_printf_s(std::ptr::null(), arg.as_ptr()), -1);
    }

    #[test]
    fn test_axle_printf_s_null_arg_substitutes_null_literal() {
        // A null string argument prints the C convention `(null)` rather
        // than dereferencing — the guard in `axle_printf_s` before the
        // `CStr::from_ptr` call.
        let fmt = CString::new("%s").expect("no interior NUL");
        let written = axle_printf_s(fmt.as_ptr(), std::ptr::null());
        assert_eq!(written as usize, "(null)".len());
    }

    #[test]
    fn test_axle_printf_0_returns_output_byte_length() {
        let fmt = CString::new("hello\\n").expect("no interior NUL");
        let written = axle_printf_0(fmt.as_ptr());
        // The format string unescapes `\n` to one byte, so the printed
        // output is "hello" + LF = 6 bytes, not the 7-byte source literal.
        assert_eq!(written, 6);
    }

    #[test]
    fn test_axle_printf_d_interpolates_and_returns_length() {
        let fmt = CString::new("n=%d").expect("no interior NUL");
        let written = axle_printf_d(fmt.as_ptr(), 123);
        assert_eq!(written as usize, "n=123".len());
    }

    #[test]
    fn test_axle_printf_ld_interpolates_and_returns_length() {
        let fmt = CString::new("n=%ld").expect("no interior NUL");
        let written = axle_printf_ld(fmt.as_ptr(), 9_000_000_000i64);
        assert_eq!(written as usize, "n=9000000000".len());
    }

    #[test]
    fn test_axle_printf_f_interpolates_and_returns_length() {
        let fmt = CString::new("n=%f").expect("no interior NUL");
        let written = axle_printf_f(fmt.as_ptr(), 2.5);
        assert_eq!(written as usize, "n=2.5".len());
    }

    // ── `axle_eprintf_*` — the stderr twins backing `eprint` / `eprintln` ──
    //
    // Each mirrors its `axle_printf_*` counterpart above; the byte-length
    // return value is the only thing a unit test can observe here (the
    // destination stream itself isn't captured), so these pin the same
    // format/argument contract on the stderr path, which a copy-paste of
    // `write_stdout` into `write_stderr` could otherwise silently drop
    // (e.g. forgetting the `%s` null-arg substitution).

    #[test]
    fn test_axle_eprintf_s_null_format_returns_negative_one() {
        let arg = CString::new("x").expect("no interior NUL");
        assert_eq!(axle_eprintf_s(std::ptr::null(), arg.as_ptr()), -1);
    }

    #[test]
    fn test_axle_eprintf_s_null_arg_substitutes_null_literal() {
        let fmt = CString::new("%s").expect("no interior NUL");
        let written = axle_eprintf_s(fmt.as_ptr(), std::ptr::null());
        assert_eq!(written as usize, "(null)".len());
    }

    #[test]
    fn test_axle_eprintf_0_returns_output_byte_length() {
        let fmt = CString::new("hello\\n").expect("no interior NUL");
        let written = axle_eprintf_0(fmt.as_ptr());
        assert_eq!(written, 6);
    }

    #[test]
    fn test_axle_eprintf_d_interpolates_and_returns_length() {
        let fmt = CString::new("n=%d").expect("no interior NUL");
        let written = axle_eprintf_d(fmt.as_ptr(), 123);
        assert_eq!(written as usize, "n=123".len());
    }

    #[test]
    fn test_axle_eprintf_ld_interpolates_and_returns_length() {
        let fmt = CString::new("n=%ld").expect("no interior NUL");
        let written = axle_eprintf_ld(fmt.as_ptr(), 9_000_000_000i64);
        assert_eq!(written as usize, "n=9000000000".len());
    }

    #[test]
    fn test_axle_eprintf_lu_interpolates_and_returns_length() {
        let fmt = CString::new("n=%lu").expect("no interior NUL");
        let written = axle_eprintf_lu(fmt.as_ptr(), 9_000_000_000u64);
        assert_eq!(written as usize, "n=9000000000".len());
    }

    #[test]
    fn test_axle_eprintf_f_interpolates_and_returns_length() {
        let fmt = CString::new("n=%f").expect("no interior NUL");
        let written = axle_eprintf_f(fmt.as_ptr(), 2.5);
        assert_eq!(written as usize, "n=2.5".len());
    }

    #[cfg(unix)]
    #[test]
    fn test_axle_libc_stdout_stderr_stdin_are_non_null() {
        // SAFETY: reading libc's static stdio handles is always safe; no
        // dereference happens here, only a null check.
        unsafe {
            assert!(!axle_libc_stdout().is_null());
            assert!(!axle_libc_stderr().is_null());
            assert!(!axle_libc_stdin().is_null());
        }
    }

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

    #[test]
    fn test_printf_length_modifier_directives_interpolate() {
        // `%ld`/`%lf`/`%lu`/`%lx` share the `%d`/`%f` argument slot — each
        // just renders the next argument's `Display` (no radix conversion),
        // exercising the `write!`-based fill on the length-modifier branch
        // (`b'l'` arm) rather than the plain `%d`/`%f` one.
        let out = interpolate_format("%ld %lf %lu %lx", &[&1i64, &2.5f64, &3u32, &255u32]);
        assert_eq!(out, "1 2.5 3 255");
    }
}
