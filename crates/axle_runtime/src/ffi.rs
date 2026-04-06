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

/// Helper: format string with values and write to stdout.
fn format_and_print(fmt: &str, args: &[&dyn std::fmt::Display]) -> c_int {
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
            match bytes[i + 1] {
                b'n' => {
                    output.push('\n');
                    i += 2;
                }
                b't' => {
                    output.push('\t');
                    i += 2;
                }
                b'r' => {
                    output.push('\r');
                    i += 2;
                }
                _ => {
                    output.push(bytes[i] as char);
                    i += 1;
                }
            }
        } else {
            output.push(bytes[i] as char);
            i += 1;
        }
    }

    match std::io::stdout().write_all(output.as_bytes()) {
        Ok(_) => output.len() as c_int,
        Err(_) => -1,
    }
}

/// printf(format, string_arg) - format string with one string argument
#[no_mangle]
pub extern "C" fn axle_printf_s(format: *const c_char, arg: *const c_char) -> c_int {
    if format.is_null() {
        return -1;
    }
    // SAFETY: format is checked for null above; pointer comes from Axle codegen's string literal.
    // String literals are static and valid UTF-8 or convertible via lossy conversion.
    let fmt = unsafe { CStr::from_ptr(format).to_string_lossy() };
    let arg_str = if arg.is_null() {
        "(null)".to_string()
    } else {
        // SAFETY: arg pointer is either null (checked above) or points to a C string from Axle codegen.
        // Valid pointers are guaranteed by the caller (Axle compiler); lossy UTF-8 conversion is safe.
        unsafe { CStr::from_ptr(arg).to_string_lossy().to_string() }
    };
    let args: &[&dyn std::fmt::Display] = &[&arg_str];
    format_and_print(&fmt, args)
}

/// printf(format, int_arg) - format string with one i32 argument
#[no_mangle]
pub extern "C" fn axle_printf_d(format: *const c_char, arg: i32) -> c_int {
    if format.is_null() {
        return -1;
    }
    // SAFETY: format is checked for null above; pointer comes from Axle codegen's string literal.
    // String literals are static and valid UTF-8 or convertible via lossy conversion.
    let fmt = unsafe { CStr::from_ptr(format).to_string_lossy() };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_print(&fmt, args)
}

/// printf(format, float_arg) - format string with one f64 argument
#[no_mangle]
pub extern "C" fn axle_printf_f(format: *const c_char, arg: f64) -> c_int {
    if format.is_null() {
        return -1;
    }
    // SAFETY: format is checked for null above; pointer comes from Axle codegen's string literal.
    // String literals are static and valid UTF-8 or convertible via lossy conversion.
    let fmt = unsafe { CStr::from_ptr(format).to_string_lossy() };
    let args: &[&dyn std::fmt::Display] = &[&arg];
    format_and_print(&fmt, args)
}

/// printf(format) - format string with no arguments (for things like "\n")
#[no_mangle]
pub extern "C" fn axle_printf_0(format: *const c_char) -> c_int {
    if format.is_null() {
        return -1;
    }
    // SAFETY: format is checked for null above; pointer comes from Axle codegen's string literal.
    // String literals are static and valid UTF-8 or convertible via lossy conversion.
    let fmt = unsafe { CStr::from_ptr(format).to_string_lossy() };
    let args: &[&dyn std::fmt::Display] = &[];
    format_and_print(&fmt, args)
}
