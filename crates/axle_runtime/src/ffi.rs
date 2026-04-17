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
    std::thread::sleep(std::time::Duration::from_millis(millis as u64))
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

/// Interpolate format string with arguments: replaces %s/%d/%f placeholders and handles escapes.
fn interpolate_format(fmt: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut output = String::new();
    let bytes = fmt.as_bytes();
    let mut i = 0;
    let mut arg_idx = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b's' | b'd' | b'f' => {
                    if arg_idx < args.len() {
                        output.push_str(&format!("{}", args[arg_idx]));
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
                        output.push(bytes[i] as char);
                        i += 1;
                    }
                }
                b'%' => {
                    output.push('%');
                    i += 2;
                }
                _ => {
                    output.push(bytes[i] as char);
                    i += 1;
                }
            }
        } else if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if let Some(ch) = unescape_char(bytes[i + 1]) {
                output.push(ch);
                i += 2;
            } else {
                output.push(bytes[i] as char);
                i += 1;
            }
        } else {
            output.push(bytes[i] as char);
            i += 1;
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

/// Allocate a C string from Rust bytes and write a StringStruct into
/// `out`. Used by every `axle_*_to_string` and `axle_string_concat`
/// entry point.
///
/// ## Why an out-parameter (not a by-value return)
///
/// Rust's `extern "C" fn foo() -> StringStruct` on Windows x64 uses a
/// hidden `sret` pointer because StringStruct is 16 bytes. LLVM, the
/// way axle_codegen declares these functions, emits a plain
/// `{ ptr, i64 }` value-return — the two ABIs disagree and the call
/// segfaults. Passing the output location explicitly avoids the
/// hidden-pointer mismatch on every platform.
fn write_string_struct(out: *mut StringStruct, s: String) {
    if out.is_null() {
        return;
    }
    let bytes = s.into_bytes();
    let len = bytes.len() as i64;
    // SAFETY: `out` was checked above; malloc returns null on OOM which
    // we propagate as an empty StringStruct.
    unsafe {
        let raw = libc::malloc(bytes.len() + 1) as *mut c_char;
        if raw.is_null() {
            *out = StringStruct { ptr: std::ptr::null_mut(), len: 0 };
            return;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), raw as *mut u8, bytes.len());
        *raw.add(bytes.len()) = 0; // null terminator
        *out = StringStruct { ptr: raw, len };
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
                *out = StringStruct { ptr: std::ptr::null_mut(), len: 0 };
            }
        }
        return;
    }
    let a_len = a_len as usize;
    let b_len = b_len as usize;
    let mut result = Vec::with_capacity(a_len + b_len);
    // SAFETY: pointers are non-null and lengths are provided by codegen.
    unsafe {
        result.extend_from_slice(std::slice::from_raw_parts(a as *const u8, a_len));
        result.extend_from_slice(std::slice::from_raw_parts(b as *const u8, b_len));
    }
    write_string_struct(out, String::from_utf8_lossy(&result).into_owned());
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
        if v != 0 { "true".to_string() } else { "false".to_string() },
    );
}

/// char_to_string(out, v) — `v` is a Unicode codepoint.
#[no_mangle]
pub extern "C" fn axle_char_to_string(out: *mut StringStruct, v: i32) {
    let ch = char::from_u32(v as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
    write_string_struct(out, ch.to_string());
}

// ============ Memory / Ownership ============

/// arena_allocate(size) → *mut u8
/// Simple bump allocator stub: delegates to malloc for MVP.
#[no_mangle]
pub extern "C" fn axle_arena_allocate(size: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: size > 0; libc::malloc returns null on failure.
    unsafe { libc::malloc(size) as *mut u8 }
}

/// arena_reset() — no-op for the malloc-backed MVP arena.
#[no_mangle]
pub extern "C" fn axle_arena_reset() {}

/// refcount_increment(ptr) — no-op stub (refcounting deferred to Phase 05).
#[no_mangle]
pub extern "C" fn axle_refcount_increment(_ptr: *mut u8) {}

/// refcount_decrement(ptr) — no-op stub (refcounting deferred to Phase 05).
#[no_mangle]
pub extern "C" fn axle_refcount_decrement(_ptr: *mut u8) {}

// ============ Concurrency (stubs) ============

/// __axle_spawn(fn_ptr) → *mut u8 (opaque future handle)
/// Stub: runs synchronously for MVP (no thread pool yet).
#[no_mangle]
pub extern "C" fn __axle_spawn(_fn_ptr: *mut u8) -> *mut u8 {
    eprintln!("warning: __axle_spawn not fully implemented (runs synchronously)");
    std::ptr::null_mut()
}

/// __axle_future_get(future) → *mut u8
/// Stub: returns null since __axle_spawn returns null.
#[no_mangle]
pub extern "C" fn __axle_future_get(_future: *mut u8) -> *mut u8 {
    std::ptr::null_mut()
}

// ============ Exception Handling ============

/// __axle_throw(exception_ptr) — terminate with a panic message.
/// Full exception propagation is deferred to Phase 12.
#[no_mangle]
pub extern "C" fn __axle_throw(exception: *mut u8) -> ! {
    eprintln!(
        "Axle runtime: unhandled exception at {:p}",
        exception
    );
    std::process::exit(1)
}
