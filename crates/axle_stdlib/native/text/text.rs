//! `std/text` — string operations and parsing.
//!
//! Pairs with `axle/text.axle`. All functions take and return
//! `AxleString` (Rust-owned UTF-8). Throwing operations
//! (`substring` out of range, `parseInt` of a malformed literal,
//! …) flow through the standard `AxleException` tail-param
//! contract.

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
/// immediately after. This is the read-side counterpart to passing a
/// `string` straight to a `char*` FFI binding: IO read paths fill a
/// libc buffer and turn the bytes into an owned `string`.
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

// ─── Length / classification ────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___stringLength(s: AxleString) -> i32 {
    s.as_str().chars().count().min(i32::MAX as usize) as i32
}

#[axle_native]
fn __axle_stdlib_text___stringIsEmpty(s: AxleString) -> bool {
    s.as_str().is_empty()
}

#[axle_native]
fn __axle_stdlib_text___stringIsBlank(s: AxleString) -> bool {
    s.as_str().chars().all(|c| c.is_whitespace())
}

// ─── Slicing (char-index aware) ─────────────────────────────

fn char_byte_index(s: &str, char_idx: usize) -> Option<usize> {
    if char_idx == 0 {
        return Some(0);
    }
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .or(if char_idx == s.chars().count() {
            Some(s.len())
        } else {
            None
        })
}

#[axle_native]
fn __axle_stdlib_text___stringSubstring(
    s: AxleString,
    start: i32,
    end: i32,
    err: *mut AxleException,
) -> AxleString {
    let view = s.as_str();
    if start < 0 || end < start {
        raise(
            err,
            exception_class_name::INDEX_OUT_OF_BOUNDS,
            format!("substring({}, {})", start, end),
        );
        return AxleString::empty();
    }
    let (Some(b0), Some(b1)) = (
        char_byte_index(view, start as usize),
        char_byte_index(view, end as usize),
    ) else {
        raise(
            err,
            exception_class_name::INDEX_OUT_OF_BOUNDS,
            format!("substring({}, {}) out of range", start, end),
        );
        return AxleString::empty();
    };
    AxleString::from_rust(view[b0..b1].to_string())
}

#[axle_native]
fn __axle_stdlib_text___stringSubstringFrom(
    s: AxleString,
    start: i32,
    err: *mut AxleException,
) -> AxleString {
    let view = s.as_str();
    if start < 0 {
        raise(
            err,
            exception_class_name::INDEX_OUT_OF_BOUNDS,
            format!("substring({}) — negative", start),
        );
        return AxleString::empty();
    }
    let Some(b0) = char_byte_index(view, start as usize) else {
        raise(
            err,
            exception_class_name::INDEX_OUT_OF_BOUNDS,
            format!("substring({}) out of range", start),
        );
        return AxleString::empty();
    };
    AxleString::from_rust(view[b0..].to_string())
}

// ─── Whitespace / case ──────────────────────────────────────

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

// ─── Search ────────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___stringStartsWith(s: AxleString, prefix: AxleString) -> bool {
    s.as_str().starts_with(prefix.as_str())
}

#[axle_native]
fn __axle_stdlib_text___stringEndsWith(s: AxleString, suffix: AxleString) -> bool {
    s.as_str().ends_with(suffix.as_str())
}

#[axle_native]
fn __axle_stdlib_text___stringContains(s: AxleString, sub: AxleString) -> bool {
    s.as_str().contains(sub.as_str())
}

#[axle_native]
fn __axle_stdlib_text___stringIndexOf(s: AxleString, sub: AxleString) -> i32 {
    s.as_str()
        .find(sub.as_str())
        .map(|b| {
            // Convert byte index to char index for a stable contract.
            s.as_str()[..b].chars().count() as i32
        })
        .unwrap_or(-1)
}

#[axle_native]
fn __axle_stdlib_text___stringLastIndexOf(s: AxleString, sub: AxleString) -> i32 {
    s.as_str()
        .rfind(sub.as_str())
        .map(|b| s.as_str()[..b].chars().count() as i32)
        .unwrap_or(-1)
}

// ─── Transformation ────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___stringReplace(
    s: AxleString,
    from: AxleString,
    to: AxleString,
) -> AxleString {
    AxleString::from_rust(s.as_str().replace(from.as_str(), to.as_str()))
}

#[axle_native]
fn __axle_stdlib_text___stringRepeat(s: AxleString, n: i32) -> AxleString {
    if n <= 0 {
        return AxleString::empty();
    }
    AxleString::from_rust(s.as_str().repeat(n as usize))
}

#[axle_native]
fn __axle_stdlib_text___stringConcat(a: AxleString, b: AxleString) -> AxleString {
    let mut s = a.as_str().to_string();
    s.push_str(b.as_str());
    AxleString::from_rust(s)
}

#[axle_native]
fn __axle_stdlib_text___stringReverse(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().chars().rev().collect())
}

// ─── Character access ──────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___stringCharAt(s: AxleString, i: i32) -> i32 {
    if i < 0 {
        return -1;
    }
    s.as_str()
        .chars()
        .nth(i as usize)
        .map(|c| c as i32)
        .unwrap_or(-1)
}

/// Raw-byte indexer: returns the byte at byte-index `i` in `s` as
/// `0..255`, or `-1` if out of range. Distinct from `charAt` which
/// walks UTF-8 codepoints — `byteAt` is what hand-rolled parsers
/// (CSV, JSON, base64, …) use to scan the underlying buffer.
#[axle_native]
fn __axle_stdlib_text___stringByteAt(s: AxleString, i: i64) -> i32 {
    if i < 0 {
        return -1;
    }
    let bytes = s.as_str().as_bytes();
    bytes.get(i as usize).map(|b| *b as i32).unwrap_or(-1)
}

#[axle_native]
fn __axle_stdlib_text___stringPadStart(s: AxleString, len: i32, c: i32) -> AxleString {
    let pad_char = char::from_u32(c as u32).unwrap_or(' ');
    let src = s.as_str();
    let cur_len = src.chars().count();
    let target = (len as usize).max(cur_len);
    let pad_count = target - cur_len;
    let mut result = String::with_capacity(pad_count + src.len());
    for _ in 0..pad_count {
        result.push(pad_char);
    }
    result.push_str(src);
    AxleString::from_rust(result)
}

#[axle_native]
fn __axle_stdlib_text___stringPadEnd(s: AxleString, len: i32, c: i32) -> AxleString {
    let pad_char = char::from_u32(c as u32).unwrap_or(' ');
    let src = s.as_str();
    let cur_len = src.chars().count();
    let target = (len as usize).max(cur_len);
    let pad_count = target - cur_len;
    let mut result = String::with_capacity(src.len() + pad_count);
    result.push_str(src);
    for _ in 0..pad_count {
        result.push(pad_char);
    }
    AxleString::from_rust(result)
}

#[axle_native]
fn __axle_stdlib_text___stringHashCode(s: AxleString) -> i32 {
    // Java-compatible polynomial hash: h = 31*h + c
    let mut h: i32 = 0;
    for c in s.as_str().chars() {
        h = h.wrapping_mul(31).wrapping_add(c as i32);
    }
    h
}

// ─── Comparison ────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___stringEquals(a: AxleString, b: AxleString) -> bool {
    a.as_str() == b.as_str()
}

#[axle_native]
fn __axle_stdlib_text___stringEqualsIgnoreCase(a: AxleString, b: AxleString) -> bool {
    a.as_str().eq_ignore_ascii_case(b.as_str())
}

#[axle_native]
fn __axle_stdlib_text___stringCompare(a: AxleString, b: AxleString) -> i32 {
    use std::cmp::Ordering;
    match a.as_str().cmp(b.as_str()) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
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

// ─── Formatting ────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_text___i32ToString(v: i32) -> AxleString {
    AxleString::from_rust(v.to_string())
}

#[axle_native]
fn __axle_stdlib_text___i64ToString(v: i64) -> AxleString {
    AxleString::from_rust(v.to_string())
}

#[axle_native]
fn __axle_stdlib_text___f64ToString(v: f64) -> AxleString {
    AxleString::from_rust(v.to_string())
}

#[axle_native]
fn __axle_stdlib_text___boolToString(v: bool) -> AxleString {
    AxleString::from_rust(if v { "true".into() } else { "false".into() })
}

// `StringBuilder` is now a pure-Axle class (a growable UTF-8 byte
// buffer) in `axle/text/text.axle` — no native handle backing.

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
    fn search_returns_char_indices() {
        // "héllo": é is one char but two bytes — char-index is 1.
        assert_eq!(__axle_stdlib_text___stringIndexOf(s("héllo"), s("l")), 2);
    }

    #[test]
    fn parse_i32_round_trip() {
        let mut e = AxleException;
        let v = __axle_stdlib_text_parseI32(s("  42 "), &mut e);
        assert_eq!(v, 42);
    }

    #[test]
    fn replace_and_concat() {
        assert_eq!(
            __axle_stdlib_text___stringReplace(s("foo bar foo"), s("foo"), s("baz")).as_str(),
            "baz bar baz"
        );
        assert_eq!(
            __axle_stdlib_text___stringConcat(s("a"), s("b")).as_str(),
            "ab"
        );
    }

    #[test]
    fn equals_ignore_case() {
        assert!(__axle_stdlib_text___stringEqualsIgnoreCase(
            s("HELLO"),
            s("hello")
        ));
    }
}
