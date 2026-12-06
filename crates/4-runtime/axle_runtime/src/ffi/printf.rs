//! Text output — the `printf` / `eprintf` families every compiled
//! `println` reaches, and the format interpolation behind them.
//!
//! Split from the process entry points beside it: those are four calls
//! into the OS, this is one rendering engine with two destinations. The
//! stdout and stderr families share every step but the stream they end
//! at, so neither can drift from the other.
//!
//! The `FILE*` handles the engine writes to come from [`stdio_streams`], which
//! also exports them to `console.axle` and `std/io`.

use alloc::borrow::Cow;
use core::ffi::CStr;
use core::str;
// `fmt::Write` (aliased `_` to avoid clashing with the `io::Write`
// below) lets `interpolate_format` render each argument straight into
// the output buffer via `write!`, sparing a `format!` String per slot.
use core::ffi::{c_char, c_int};
use core::fmt::Write as _;
use core::slice;

#[path = "stdio_streams.rs"]
mod stdio_streams;

pub use stdio_streams::{axle_libc_stderr, axle_libc_stdin, axle_libc_stdout};

/// Append `bytes` decoded as UTF-8, one `U+FFFD` per malformed sequence.
///
/// What `String::from_utf8_lossy` answers, spelled over `core::str` because the
/// `CStr` form is an undefined symbol in the object holding this crate's
/// `extern "C"` entries, which the linker follows into `alloc` and `std` in
/// every program. Substituting rather than stopping at the first error keeps
/// the rest of a `println` of arbitrary bytes.
fn push_lossy(output: &mut String, bytes: &[u8]) {
    let mut rest = bytes;
    loop {
        let error = match str::from_utf8(rest) {
            Ok(text) => {
                output.push_str(text);
                return;
            }
            Err(e) => e,
        };
        let (valid, after) = rest.split_at(error.valid_up_to());
        output.push_str(str::from_utf8(valid).unwrap_or(""));
        output.push(char::REPLACEMENT_CHARACTER);
        match error.error_len() {
            Some(malformed) => rest = &after[malformed..],
            // The input ends mid-sequence: nothing follows to decode.
            None => return,
        }
    }
}

/// Decode a C format string. Borrowed when it is valid UTF-8 (a codegen-interned
/// literal), copied only to substitute malformed bytes; the borrow is the
/// caller's, so the text cannot be kept past the call.
fn decode_format<'a>(fmt_ptr: &'a *const c_char) -> Option<Cow<'a, str>> {
    if fmt_ptr.is_null() {
        return None;
    }
    // SAFETY: non-null, from codegen's string literals; the `CStr` lives no
    // longer than the borrow of the pointer.
    let bytes: &'a [u8] = unsafe { CStr::from_ptr(*fmt_ptr) }.to_bytes();
    Some(match str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => {
            let mut lossy = String::new();
            push_lossy(&mut lossy, bytes);
            Cow::Owned(lossy)
        }
    })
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

/// Copy the whole UTF-8 character starting at byte `i` of `fmt` into `output`
/// and return its byte width. The scanner indexes bytes, but a literal byte may
/// lead a multi-byte sequence; pushing `byte as char` would turn every
/// non-ASCII character into Latin-1.
fn push_literal_char(output: &mut String, fmt: &str, i: usize) -> usize {
    let ch = fmt[i..].chars().next().unwrap_or('\u{FFFD}');
    output.push(ch);
    ch.len_utf8()
}

/// How the directive that consumes a slot renders it.
///
/// `%c`, `%b` and `%d` reach the same wrapper (a `char` and a `bool` are both
/// an `i32` at the ABI), so only the directive says which rendering was asked
/// for; those arguments travel as [`Slot::CodePoint`] and become text where the
/// directive is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Directive {
    /// A number, rendered through `Display`.
    Number,
    /// A Unicode scalar.
    Char,
    /// `true` / `false`, from the `i1` the caller widened.
    Bool,
}

/// One argument slot, rendered by the directive that consumes it.
enum Slot<'a> {
    /// Rendered through `core::fmt::Display`, whatever the directive.
    Show(&'a dyn core::fmt::Display),
    /// An `i32` the directive above turns into a character, a boolean or a
    /// number.
    CodePoint(i32),
    /// A `%s` argument: the payload pointer of an Axle `string`, or null. Its
    /// byte length is the header that precedes the payload, not a scan to a
    /// NUL — a payload may hold one (`stringFromBytesRaw` keeps every byte),
    /// and a `CStr` view would stop there.
    AxleString(*const c_char),
}

/// Append one argument slot, under the directive that consumed it. A code point
/// outside Unicode's scalar range prints `U+FFFD` rather than digits, which a
/// `%c` would read as text the program meant to print.
fn push_slot(output: &mut String, slot: &Slot<'_>, directive: Directive) {
    match slot {
        Slot::CodePoint(v) if directive == Directive::Char => {
            output.push(char::from_u32(*v as u32).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        Slot::CodePoint(v) if directive == Directive::Bool => {
            output.push_str(if *v != 0 { "true" } else { "false" });
        }
        // Infallible: `fmt::Write for String` never errors.
        Slot::CodePoint(v) => {
            let _ = write!(output, "{v}");
        }
        Slot::Show(d) => {
            let _ = write!(output, "{d}");
        }
        Slot::AxleString(arg) if arg.is_null() => output.push_str("(null)"),
        Slot::AxleString(arg) => {
            // The length header is the payload's own count; scanning for a NUL
            // instead would drop everything after an interior one, and
            // `stringFromBytesRaw` can build exactly such a value.
            let len = crate::marshal::axle_string_byte_len(*arg);
            // SAFETY: non-null (the arm above), and every `%s` argument is an
            // Axle `string` value codegen passes — the header invariant makes
            // `len` bytes at `arg` readable for the duration of the call.
            let bytes = unsafe { slice::from_raw_parts(*arg as *const u8, len as usize) };
            push_lossy(output, bytes);
        }
    }
}

/// Replace the `%` directives the `printf_spec` table emits (`%d`, `%ld`, `%lu`,
/// `%f`, `%s`, `%c`, `%b`) and the escapes. The format never reaches libc's
/// `printf`, so a directive means what the table says.
///
/// A directive with no argument left is copied literally: swallowing it would
/// hide text the program wrote.
fn interpolate_format(fmt: &str, args: &[Slot<'_>]) -> String {
    let mut output = String::with_capacity(fmt.len());
    let bytes = fmt.as_bytes();
    let mut i = 0;
    let mut arg_idx = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b's' | b'd' | b'f' | b'c' | b'b' => {
                    if arg_idx < args.len() {
                        let directive = match bytes[i + 1] {
                            b'c' => Directive::Char,
                            b'b' => Directive::Bool,
                            _ => Directive::Number,
                        };
                        push_slot(&mut output, &args[arg_idx], directive);
                        arg_idx += 1;
                    } else {
                        output.push('%');
                        output.push(bytes[i + 1] as char);
                    }
                    i += 2;
                }
                // Length modifiers (`%ld`, `%lu`, `%lf`) take the same slot as
                // `%d`/`%f`: `Display` renders whichever width codegen picked.
                b'l' if i + 2 < bytes.len() => {
                    let spec = bytes[i + 2];
                    if matches!(spec, b'd' | b'u' | b'x' | b'f') {
                        if arg_idx < args.len() {
                            push_slot(&mut output, &args[arg_idx], Directive::Number);
                            arg_idx += 1;
                        } else {
                            output.push('%');
                            output.push('l');
                            output.push(spec as char);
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

/// Which of the two standard streams a `printf` wrapper writes to. Named
/// rather than a bare `bool` so a call site says `Stream::Stderr` instead of
/// `true`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stream {
    Stdout,
    Stderr,
}

/// Write `output` to `stream`, returning its byte length or `-1`.
///
/// Only stdout is flushed: `Stderr` is unbuffered, so each `write_all`
/// already reaches the OS, while a buffered stdout would otherwise hold a
/// prompt back behind a missing newline.
fn write_stream(stream: Stream, output: &str) -> c_int {
    let bytes = output.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    // libc's stream, not `std::io::stdout()`: std's is reached through a
    // thread-local whose TLS teardown callback roots the panic printer. Nothing
    // lost — `__axle_exit` flushes these streams.
    // SAFETY: the handle is libc's own; `bytes` is a live slice for the
    // call and `fwrite` reads exactly `len` bytes from it.
    let wrote = unsafe {
        let handle = match stream {
            Stream::Stdout => axle_libc_stdout(),
            Stream::Stderr => axle_libc_stderr(),
        };
        let n = libc::fwrite(bytes.as_ptr().cast(), 1, bytes.len(), handle);
        if matches!(stream, Stream::Stdout) {
            libc::fflush(handle);
        }
        n
    };
    if wrote != bytes.len() {
        return -1;
    }
    reported_length(output.len())
}

/// The byte count a write reports: saturated at what a `c_int` holds, because
/// a wrapped count above that would read as the `-1` of a failed write.
fn reported_length(len: usize) -> c_int {
    c_int::try_from(len).unwrap_or(c_int::MAX)
}

/// The whole body every `axle_printf_*` / `axle_eprintf_*` wrapper shares:
/// decode the format string, interpolate the arguments into it, and write the
/// result to `stream`. A null format is refused with `-1` rather than
/// dereferenced.
///
/// The wrappers exist only to fix the ABI shape of one argument slot — the
/// typed signature is the whole of what distinguishes them, so it is the whole
/// of what they carry, and the shared body lives here in one copy where the
/// stdout and stderr families cannot drift apart.
fn emit_formatted(stream: Stream, format: *const c_char, args: &[Slot<'_>]) -> c_int {
    let Some(fmt) = decode_format(&format) else {
        return -1;
    };
    write_stream(stream, &interpolate_format(&fmt, args))
}

/// printf(format, string_arg) - format string with one string argument
#[no_mangle]
pub extern "C" fn axle_printf_s(format: *const c_char, arg: *const c_char) -> c_int {
    emit_formatted(Stream::Stdout, format, &[Slot::AxleString(arg)])
}

/// printf(format, int_arg) - format string with one i32 argument
#[no_mangle]
pub extern "C" fn axle_printf_d(format: *const c_char, arg: i32) -> c_int {
    emit_formatted(Stream::Stdout, format, &[Slot::CodePoint(arg)])
}

/// printf(format, i64_arg) - format string with one i64 argument
#[no_mangle]
pub extern "C" fn axle_printf_ld(format: *const c_char, arg: i64) -> c_int {
    emit_formatted(Stream::Stdout, format, &[Slot::Show(&arg)])
}

/// printf(format, u64_arg) - format string with one u64 argument.
///
/// The unsigned twin of [`axle_printf_ld`]. Codegen hands both the same 64
/// bits; the difference is the type this signature reads them as, and so which
/// `std::fmt::Display` renders them. Without it a `u64` above `i64::MAX` prints negative.
#[no_mangle]
pub extern "C" fn axle_printf_lu(format: *const c_char, arg: u64) -> c_int {
    emit_formatted(Stream::Stdout, format, &[Slot::Show(&arg)])
}

/// printf(format, float_arg) - format string with one f64 argument
#[no_mangle]
pub extern "C" fn axle_printf_f(format: *const c_char, arg: f64) -> c_int {
    emit_formatted(Stream::Stdout, format, &[Slot::Show(&arg)])
}

/// printf(format) - format string with no arguments (a bare newline, say)
#[no_mangle]
pub extern "C" fn axle_printf_0(format: *const c_char) -> c_int {
    emit_formatted(Stream::Stdout, format, &[])
}

// ============ I/O (eprintf) — the stderr twin of the family above ========
//
// `eprint`/`eprintln` route here; the only difference from the stdout family is
// the `Stream` each fixes, on the `emit_formatted` body both share — so a fix to
// one is a fix to both by construction.

/// eprintf(format, string_arg) - format string with one string argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_s(format: *const c_char, arg: *const c_char) -> c_int {
    emit_formatted(Stream::Stderr, format, &[Slot::AxleString(arg)])
}

/// eprintf(format, int_arg) - format string with one i32 argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_d(format: *const c_char, arg: i32) -> c_int {
    emit_formatted(Stream::Stderr, format, &[Slot::CodePoint(arg)])
}

/// eprintf(format, i64_arg) - format string with one i64 argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_ld(format: *const c_char, arg: i64) -> c_int {
    emit_formatted(Stream::Stderr, format, &[Slot::Show(&arg)])
}

/// eprintf(format, u64_arg) - format string with one u64 argument, to stderr.
/// The unsigned twin of [`axle_eprintf_ld`], mirroring [`axle_printf_lu`].
#[no_mangle]
pub extern "C" fn axle_eprintf_lu(format: *const c_char, arg: u64) -> c_int {
    emit_formatted(Stream::Stderr, format, &[Slot::Show(&arg)])
}

/// eprintf(format, float_arg) - format string with one f64 argument, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_f(format: *const c_char, arg: f64) -> c_int {
    emit_formatted(Stream::Stderr, format, &[Slot::Show(&arg)])
}

/// eprintf(format) - format string with no arguments, to stderr
#[no_mangle]
pub extern "C" fn axle_eprintf_0(format: *const c_char) -> c_int {
    emit_formatted(Stream::Stderr, format, &[])
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::ptr;

    use super::*;

    #[test]
    fn test_reported_length_saturates_instead_of_wrapping_negative() {
        assert_eq!(reported_length(usize::MAX), c_int::MAX);
        assert_eq!(reported_length(5), 5);
    }

    /// An Axle `string` for a `%s` slot: length header, the bytes verbatim
    /// (an interior NUL included) and the trailing NUL. Ownership transfers to
    /// the caller, which releases it with `axle_string_free`.
    fn axle_arg(bytes: &[u8]) -> *const c_char {
        let owned =
            crate::marshal::AxleString::build(bytes.len(), |buf| buf.copy_from_slice(bytes));
        owned.into_raw_i64() as *const c_char
    }

    #[test]
    fn test_decode_format_null_pointer_returns_none() {
        assert!(decode_format(&ptr::null()).is_none());
    }

    #[test]
    fn test_decode_format_valid_utf8_round_trips() {
        let c = CString::new("hello %s").expect("no interior NUL");
        let raw = c.as_ptr();
        let decoded = decode_format(&raw).expect("non-null pointer must decode");
        assert_eq!(decoded, "hello %s");
    }

    /// A malformed `%s` argument keeps the substitution `to_string_lossy`
    /// made: one `U+FFFD` per bad sequence, and the **rest of the string still
    /// printed**. This is the path a `println` of arbitrary bytes takes — an
    /// Axle `string` is a byte buffer, so a program can build one — and a
    /// decoder that stopped at the first bad byte would silently drop the tail
    /// of a line rather than mark it.
    #[test]
    fn test_push_lossy_substitutes_each_bad_sequence_and_keeps_the_tail() {
        let mut out = String::new();
        push_lossy(&mut out, b"ab\xFFcd");
        assert_eq!(out, "ab\u{FFFD}cd");
    }

    /// Input ending mid-sequence marks the truncation once and stops — there
    /// is nothing after it to decode.
    #[test]
    fn test_push_lossy_marks_a_sequence_cut_by_the_end_of_input() {
        let mut out = String::new();
        // The lead bytes of a three-byte sequence, with the last one missing.
        push_lossy(&mut out, b"ok\xE2\x82");
        assert_eq!(out, "ok\u{FFFD}");
    }

    /// Multi-byte text survives the decode untouched — the guard against a
    /// path that replaced every non-ASCII byte.
    #[test]
    fn test_push_lossy_passes_valid_multibyte_text_through() {
        let mut out = String::new();
        push_lossy(&mut out, "héllo €".as_bytes());
        assert_eq!(out, "héllo €");
    }

    /// A format string that is not UTF-8 is decoded the same way rather than
    /// refused, so the literal text around the bad byte still prints.
    #[test]
    fn test_decode_format_malformed_utf8_substitutes_rather_than_failing() {
        let c = CString::new(b"a\xFFb".to_vec()).expect("no interior NUL");
        let raw = c.as_ptr();
        let decoded = decode_format(&raw).expect("non-null pointer must decode");
        assert_eq!(decoded, "a\u{FFFD}b");
    }

    /// The `%s` slot answers what the whole family prints, so the byte count a
    /// caller reads back is the decoded length and not the raw one.
    #[test]
    fn test_axle_printf_s_malformed_argument_writes_the_replacement_character() {
        let fmt = CString::new("%s").expect("no interior NUL");
        let arg = axle_arg(b"ab\xFFcd");
        let written = axle_printf_s(fmt.as_ptr(), arg);
        assert_eq!(written as usize, "ab\u{FFFD}cd".len());
        // SAFETY: `arg` came from `axle_arg` and is released once here.
        unsafe { crate::marshal::axle_string_free(arg) };
    }

    /// An interior NUL belongs to the payload, not to its end: the whole string
    /// prints. `stringFromBytesRaw` preserves such a byte, so a `%s` that
    /// stopped there would silently drop the tail of a line.
    #[test]
    fn test_axle_printf_s_prints_a_string_with_an_interior_nul_whole() {
        let fmt = CString::new("%s").expect("no interior NUL");
        let arg = axle_arg(b"A\0B");
        let written = axle_printf_s(fmt.as_ptr(), arg);
        assert_eq!(written as usize, 3);
        // SAFETY: `arg` came from `axle_arg` and is released once here.
        unsafe { crate::marshal::axle_string_free(arg) };
    }

    /// The control: the same path over a payload with no NUL, so the assertion
    /// above is about the interior byte rather than about the length read.
    #[test]
    fn test_axle_printf_s_prints_a_string_without_a_nul_whole() {
        let fmt = CString::new("%s").expect("no interior NUL");
        let arg = axle_arg(b"AB");
        let written = axle_printf_s(fmt.as_ptr(), arg);
        assert_eq!(written as usize, 2);
        // SAFETY: `arg` came from `axle_arg` and is released once here.
        unsafe { crate::marshal::axle_string_free(arg) };
    }

    /// The rendered text, not just its length: the NUL stays where the payload
    /// put it and the byte after it is still printed.
    #[test]
    fn test_push_slot_renders_an_interior_nul_and_the_bytes_after_it() {
        let arg = axle_arg(b"A\0B");
        let out = interpolate_format("%s", &[Slot::AxleString(arg)]);
        assert_eq!(out.as_bytes(), b"A\0B");
        // SAFETY: `arg` came from `axle_arg` and is released once here.
        unsafe { crate::marshal::axle_string_free(arg) };
    }

    #[test]
    fn test_axle_printf_s_null_format_returns_negative_one() {
        let arg = axle_arg(b"x");
        assert_eq!(axle_printf_s(ptr::null(), arg), -1);
        // SAFETY: `arg` came from `axle_arg` and is released once here.
        unsafe { crate::marshal::axle_string_free(arg) };
    }

    #[test]
    fn test_axle_printf_s_null_arg_substitutes_null_literal() {
        // A null string argument prints the C convention `(null)` rather
        // than dereferencing — the guard in `axle_printf_s` before the length
        // header is read.
        let fmt = CString::new("%s").expect("no interior NUL");
        let written = axle_printf_s(fmt.as_ptr(), ptr::null());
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
    fn test_axle_printf_d_under_the_char_directive_writes_one_character() {
        // `print(c)` reaches for a `char` through the FFI boundary: "A" is one
        // byte, where copying the `"%c"` literal out verbatim would be two.
        let fmt = CString::new("%c").expect("no interior NUL");
        let written = axle_printf_d(fmt.as_ptr(), 'A' as i32);
        assert_eq!(written as usize, "A".len());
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
    // Mirrors of the `axle_printf_*` tests above: only the byte-length return
    // is observable here, and both families share one `emit_formatted` body.

    #[test]
    fn test_axle_eprintf_s_null_format_returns_negative_one() {
        let arg = axle_arg(b"x");
        assert_eq!(axle_eprintf_s(ptr::null(), arg), -1);
        // SAFETY: `arg` came from `axle_arg` and is released once here.
        unsafe { crate::marshal::axle_string_free(arg) };
    }

    #[test]
    fn test_axle_eprintf_s_null_arg_substitutes_null_literal() {
        let fmt = CString::new("%s").expect("no interior NUL");
        let written = axle_eprintf_s(fmt.as_ptr(), ptr::null());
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
        // verbatim: widening each byte with `as char` would re-encode every
        // continuation byte as a separate Latin-1 codepoint (mojibake).
        let fmt = "café €1 🦀 %s end";
        let out = interpolate_format(fmt, &[Slot::Show(&"X")]);
        assert_eq!(out, "café €1 🦀 X end");
    }

    #[test]
    fn test_printf_directives_still_interpolate() {
        // The UTF-8-safe literal copy must not disturb directive handling.
        let out = interpolate_format(
            "%d + %d = %d (%%)",
            &[Slot::Show(&1i32), Slot::Show(&2i32), Slot::Show(&3i32)],
        );
        assert_eq!(out, "1 + 2 = 3 (%)");
    }

    #[test]
    fn test_printf_directive_without_an_argument_prints_literally() {
        // Two directives, one argument: the second is copied, so the missing
        // argument is visible in the output instead of vanishing.
        let out = interpolate_format("%d %d", &[Slot::Show(&1i32)]);
        assert_eq!(out, "1 %d");
    }

    #[test]
    fn test_printf_length_directive_without_an_argument_prints_literally() {
        let out = interpolate_format("%ld", &[]);
        assert_eq!(out, "%ld");
    }

    #[test]
    fn test_printf_escape_and_unknown_percent_l_are_literal() {
        // `\t` unescapes; a bare `%l` with no spec is copied as literal text.
        let out = interpolate_format("a\\tb %lz", &[]);
        assert_eq!(out, "a\tb %lz");
    }

    #[test]
    fn test_printf_char_directive_renders_the_code_point_as_a_character() {
        // `%c` and `%d` land on the same wrapper — a `char` is an `i32` code
        // point at the ABI — so only the directive says which rendering the
        // program asked for. Rendering `%c` through `std::fmt::Display` prints `65`
        // where the program wrote `'A'`.
        let out = interpolate_format("%c\n", &[Slot::CodePoint(65)]);
        assert_eq!(out, "A\n");
        let out = interpolate_format("%c", &[Slot::CodePoint(0x1F980)]);
        assert_eq!(out, "\u{1F980}");
    }

    #[test]
    fn test_printf_code_point_slot_under_percent_d_is_a_number() {
        // The other half of the same reading: the shared wrapper still renders
        // an ordinary `i32` as a number under `%d`.
        let out = interpolate_format("%d", &[Slot::CodePoint(65)]);
        assert_eq!(out, "65");
    }

    #[test]
    fn test_printf_char_directive_out_of_unicode_range_is_the_replacement() {
        // A value with no scalar to print writes `U+FFFD` rather than digits:
        // a `%c` directive is a program asking for a character, and a digit
        // run there reads as text it meant to print.
        let out = interpolate_format("%c", &[Slot::CodePoint(-1)]);
        assert_eq!(out, "\u{FFFD}");
    }

    #[test]
    fn test_printf_length_modifier_directives_interpolate() {
        // `%ld`/`%lf`/`%lu`/`%lx` share the `%d`/`%f` argument slot — each
        // just renders the next argument's `std::fmt::Display` (no radix conversion),
        // exercising the `write!`-based fill on the length-modifier branch
        // (`b'l'` arm) rather than the plain `%d`/`%f` one.
        let out = interpolate_format(
            "%ld %lf %lu %lx",
            &[
                Slot::Show(&1i64),
                Slot::Show(&2.5f64),
                Slot::Show(&3u32),
                Slot::Show(&255u32),
            ],
        );
        assert_eq!(out, "1 2.5 3 255");
    }
}
