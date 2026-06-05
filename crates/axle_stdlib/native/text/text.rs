//! `std/text` — the native half of the string operations.
//!
//! Only the operations that cannot be reproduced byte-for-byte in
//! pure Axle stay here:
//!
//! - `stringFromBytes` / `__string_concat` / `__stringByteAt` — the
//!   raw bridges between libc buffers and owned `string`s (and the
//!   byte primitive every pure-Axle scanner reads through).
//! - Unicode-sensitive ops: `__stringIsBlank`, `__stringTrim*`,
//!   `__stringToLowerCase` / `__stringToUpperCase`.
//! - Parsing that trims Unicode whitespace (`parseI32` / `parseI64` /
//!   `parseBool`) and IEEE-754 parse / format (`parseF64` /
//!   `__f64ToString`).
//!
//! Everything else — search, comparison, character-index slicing,
//! formatting, the polynomial hash, and the `StringBuilder` class —
//! lives in `axle/text/text.axle`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

fn raise(_err: *mut AxleException, class: &'static str, msg: String) -> bool {
    // `_err` is unused — codegen omits the out-param; propagation
    // flows through `AxleException::raise` → `axle_native_throw`.
    AxleException::raise(class, &msg);
    false
}

/// `std/text::__string_concat(a : string, b : string) : string` —
/// the runtime helper that backs `a + b` when either operand is a
/// string. Returns an owned `AxleString` — the Axle runtime takes
/// ownership.
#[axle_native]
fn __axle_stdlib_text___string_concat(a: AxleString, b: AxleString) -> AxleString {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(a.as_str());
    s.push_str(b.as_str());
    AxleString::from_rust(s)
}

/// Build an owned `string` by copying `len` bytes from a raw buffer
/// (UTF-8, lossy — invalid sequences become U+FFFD). The new string
/// owns an independent allocation, so the caller may free `buf`
/// immediately after.
#[axle_native]
fn __axle_stdlib_text_stringFromBytes(buf: *const u8, len: i64) -> AxleString {
    if buf.is_null() || len <= 0 {
        return AxleString::empty();
    }
    // SAFETY: the caller guarantees `buf` points at ≥ `len` readable
    // bytes (the buffer a libc `read` just filled); `len > 0` is checked
    // above. The bytes are copied into an owned `String`, so no aliasing
    // outlives this call.
    let slice = unsafe { std::slice::from_raw_parts(buf, len as usize) };
    // Fast path: already-valid UTF-8 (StringBuilder content, ASCII, a
    // text file) builds the owned string in one allocation. Only
    // genuinely invalid bytes (a binary read) pay the lossy
    // re-encoding's extra String allocation.
    match std::str::from_utf8(slice) {
        Ok(_) => AxleString::from_bytes(slice),
        Err(_) => AxleString::from_rust(String::from_utf8_lossy(slice).into_owned()),
    }
}

/// Byte length of `s` in O(1) — a load of the length header every Axle
/// string carries (`marshal::alloc_string`), not a `strlen` scan. The
/// byte-count primitive the hot text paths use instead of libc `strlen`.
#[axle_native]
fn __axle_stdlib_text_strByteLen(s: AxleString) -> i64 {
    s.len() as i64
}

/// Raw-byte indexer: returns the byte at byte-index `i` in `s` as
/// `0..255`, or `-1` if out of range. Distinct from `charAt` which
/// walks UTF-8 codepoints — `byteAt` is the primitive every
/// hand-rolled parser (CSV, JSON, base64, …) uses to scan the
/// underlying buffer, and the foundation the pure-Axle string
/// operations read through.
#[axle_native]
fn __axle_stdlib_text___stringByteAt(s: AxleString, i: i64) -> i32 {
    if i < 0 {
        return -1;
    }
    let bytes = s.as_str().as_bytes();
    bytes.get(i as usize).map(|b| *b as i32).unwrap_or(-1)
}

// ─── Unicode-sensitive classification / case ────────────────

#[axle_native]
fn __axle_stdlib_text___stringIsBlank(s: AxleString) -> bool {
    s.as_str().chars().all(|c| c.is_whitespace())
}

#[axle_native]
fn __axle_stdlib_text___stringTrim(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().trim().to_string())
}

#[axle_native]
fn __axle_stdlib_text___stringTrimStart(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().trim_start().to_string())
}

#[axle_native]
fn __axle_stdlib_text___stringTrimEnd(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().trim_end().to_string())
}

#[axle_native]
fn __axle_stdlib_text___stringToLowerCase(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().to_lowercase())
}

#[axle_native]
fn __axle_stdlib_text___stringToUpperCase(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().to_uppercase())
}

// ─── Parsing ───────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text_parseI32(s: AxleString, err: *mut AxleException) -> i32 {
    match s.as_str().trim().parse::<i32>() {
        Ok(v) => v,
        Err(e) => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseI32({:?}): {}", s.as_str(), e),
            );
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_text_parseI64(s: AxleString, err: *mut AxleException) -> i64 {
    match s.as_str().trim().parse::<i64>() {
        Ok(v) => v,
        Err(e) => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseI64({:?}): {}", s.as_str(), e),
            );
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_text_parseF64(s: AxleString, err: *mut AxleException) -> f64 {
    match s.as_str().trim().parse::<f64>() {
        Ok(v) => v,
        Err(e) => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseF64({:?}): {}", s.as_str(), e),
            );
            0.0
        }
    }
}

#[axle_native]
fn __axle_stdlib_text_parseBool(s: AxleString, err: *mut AxleException) -> bool {
    match s.as_str().trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => true,
        "false" | "0" | "no" => false,
        other => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseBool({:?})", other),
            );
            false
        }
    }
}

// ─── Float formatting ──────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___f64ToString(v: f64) -> AxleString {
    AxleString::from_rust(v.to_string())
}

// `StringBuilder` and the byte-level string operations are pure-Axle
// in `axle/text/text.axle`.

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn trim_strips_both_ends() {
        let t = __axle_stdlib_text___stringTrim(s("  hi  "));
        assert_eq!(t.as_str(), "hi");
    }

    #[test]
    fn case_round_trip() {
        assert_eq!(
            __axle_stdlib_text___stringToLowerCase(s("Hello")).as_str(),
            "hello"
        );
        assert_eq!(
            __axle_stdlib_text___stringToUpperCase(s("Hello")).as_str(),
            "HELLO"
        );
    }

    #[test]
    fn parse_i32_round_trip() {
        let mut e = AxleException;
        let v = __axle_stdlib_text_parseI32(s("  42 "), &mut e);
        assert_eq!(v, 42);
    }

    #[test]
    fn byte_at_reads_raw_bytes() {
        assert_eq!(__axle_stdlib_text___stringByteAt(s("AB"), 0), 65);
        assert_eq!(__axle_stdlib_text___stringByteAt(s("AB"), 2), -1);
    }
}
