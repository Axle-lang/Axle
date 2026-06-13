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
    // Both operands are runtime-built `AxleString`s — already valid,
    // NUL-free UTF-8 — so their concatenation is too. Build the result in
    // one allocation, filled in place (no intermediate `String`).
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    AxleString::build(ab.len() + bb.len(), |buf| {
        let (head, tail) = buf.split_at_mut(ab.len());
        head.copy_from_slice(ab);
        tail.copy_from_slice(bb);
    })
}

/// `std/text::__charCountPrefix(s, byteEnd) : i32` — UTF-8 character count
/// of `s[0, byteEnd)`: the bytes that are not continuation bytes
/// (`0b10xxxxxx`). One pass over the borrowed slice; backs `length`,
/// `indexOf`/`lastIndexOf`, and the `substring` character-offset maths.
#[axle_native]
fn __axle_stdlib_text___charCountPrefix(s: AxleString, byte_end: i64) -> i32 {
    let bytes = s.as_bytes();
    let end = (byte_end.max(0) as usize).min(bytes.len());
    let count = bytes[..end].iter().filter(|&&b| b & 0xC0 != 0x80).count();
    // The Axle surface types the character count as `i32`; saturate rather
    // than wrap to a negative for a (pathological, > 2 GB) string.
    count.min(i32::MAX as usize) as i32
}

/// `std/text::__txtFormatDecimal(v : i64) : string` — base-10 text of a
/// signed 64-bit integer, backing `i64ToString`. Counts the digits, then
/// formats them in place into a single right-sized allocation (no scratch
/// buffer, no reversal pass, no `bytesToString` re-validation/re-copy).
#[axle_native]
fn __axle_stdlib_text___txtFormatDecimal(v: i64) -> AxleString {
    let negative = v < 0;
    let mag: u64 = v.unsigned_abs(); // correct for i64::MIN, unlike `-v`
    let mut digits = 1usize;
    let mut t = mag / 10;
    while t > 0 {
        digits += 1;
        t /= 10;
    }
    let len = digits + negative as usize;
    AxleString::build(len, |buf| {
        let mut m = mag;
        let mut i = len;
        loop {
            i -= 1;
            buf[i] = b'0' + (m % 10) as u8;
            m /= 10;
            if m == 0 {
                break;
            }
        }
        if negative {
            buf[0] = b'-';
        }
    })
}

/// `std/text::__stringRepeat(s : string, n : i32) : string` — `s`
/// concatenated `n` times (`""` when `n <= 0` or `s` is empty). Backs
/// the `String.repeat` method. Builds the `n * s.len()` payload in a
/// single allocation, filled in place — a repetition of valid UTF-8 is
/// valid UTF-8, so no per-byte validation or re-copy is needed (the
/// scratch-buffer-then-`from_bytes` shape would touch the bytes 3-4×).
#[axle_native]
fn __axle_stdlib_text___stringRepeat(s: AxleString, n: i32) -> AxleString {
    if n <= 0 {
        return AxleString::empty();
    }
    let src = s.as_bytes();
    let unit = src.len();
    if unit == 0 {
        return AxleString::empty();
    }
    // `unit * n` can overflow for a large string repeated many times — in
    // debug that panics across the FFI boundary, in release it wraps to a
    // tiny allocation the fill loop then overruns. Treat overflow as the
    // empty string, mirroring the `n <= 0` guard above.
    let Some(total) = unit.checked_mul(n as usize) else {
        return AxleString::empty();
    };
    AxleString::build(total, |buf| {
        // Doubling fill: write the unit once, then copy the already-filled
        // prefix onto itself, geometrically — O(log n) large memcpys instead
        // of n tiny ones (bandwidth-bound, not call-overhead-bound).
        buf[..unit].copy_from_slice(src);
        let mut filled = unit;
        while filled < buf.len() {
            let chunk = filled.min(buf.len() - filled);
            let (done, rest) = buf.split_at_mut(filled);
            rest[..chunk].copy_from_slice(&done[..chunk]);
            filled += chunk;
        }
    })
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
    // `as_bytes` is an O(1) header-length view; `as_str` would re-validate
    // the WHOLE string as UTF-8 on every call, making every per-byte scan
    // (`length`, `reverse`, `hashCode`, `indexOf`, …) O(n²) on the length.
    s.as_bytes()
        .get(i as usize)
        .map(|b| *b as i32)
        .unwrap_or(-1)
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
        // Multibyte: byteAt is raw bytes, not codepoints (é = C3 A9).
        assert_eq!(__axle_stdlib_text___stringByteAt(s("é"), 0), 0xC3);
        assert_eq!(__axle_stdlib_text___stringByteAt(s("é"), 1), 0xA9);
    }

    #[test]
    fn char_count_prefix_counts_codepoints() {
        // ASCII: char count == byte count.
        assert_eq!(__axle_stdlib_text___charCountPrefix(s("hello"), 5), 5);
        // Multibyte: "héllo" = h é(2) l l o = 6 bytes, 5 chars.
        assert_eq!(__axle_stdlib_text___charCountPrefix(s("héllo"), 6), 5);
        // Prefix stops mid-string; byteEnd clamps to len and floors at 0.
        assert_eq!(__axle_stdlib_text___charCountPrefix(s("hello"), 3), 3);
        assert_eq!(__axle_stdlib_text___charCountPrefix(s("hello"), 99), 5);
        assert_eq!(__axle_stdlib_text___charCountPrefix(s("hello"), -1), 0);
    }

    #[test]
    fn repeat_concatenates_n_copies() {
        assert_eq!(
            __axle_stdlib_text___stringRepeat(s("ab"), 3).as_str(),
            "ababab"
        );
        assert_eq!(__axle_stdlib_text___stringRepeat(s("x"), 1).as_str(), "x");
    }

    #[test]
    fn repeat_non_positive_or_empty_is_empty() {
        assert!(__axle_stdlib_text___stringRepeat(s("ab"), 0).is_empty());
        assert!(__axle_stdlib_text___stringRepeat(s("ab"), -2).is_empty());
        assert!(__axle_stdlib_text___stringRepeat(s(""), 5).is_empty());
    }

    #[test]
    fn format_decimal_matches_rust_across_edges() {
        for v in [
            0i64,
            7,
            -7,
            42,
            -42,
            100,
            1000000007,
            i64::MAX,
            i64::MIN,
            -1,
        ] {
            assert_eq!(
                __axle_stdlib_text___txtFormatDecimal(v).as_str(),
                v.to_string(),
                "i64ToString({v})"
            );
        }
    }

    #[test]
    fn concat_joins_in_one_alloc() {
        assert_eq!(
            __axle_stdlib_text___string_concat(s("ab"), s("cde")).as_str(),
            "abcde"
        );
        assert_eq!(
            __axle_stdlib_text___string_concat(s(""), s("x")).as_str(),
            "x"
        );
        assert_eq!(
            __axle_stdlib_text___string_concat(s("x"), s("")).as_str(),
            "x"
        );
        assert!(__axle_stdlib_text___string_concat(s(""), s("")).is_empty());
    }
}
