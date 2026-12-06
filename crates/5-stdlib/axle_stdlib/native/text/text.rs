//! `std/text` — the native half of the string operations.
//!
//! Only the operations that cannot be reproduced byte-for-byte in
//! pure Axle stay here:
//!
//! - `stringFromBytes` / `stringFromBytesRaw` / `__string_concat` — the raw
//!   bridges between libc buffers and owned `string`s: the first validating
//!   (an interior NUL raises `IllegalArgumentException`), the second total
//!   (a builder that already holds the bytes keeps all of them).
//! - Unicode-sensitive ops: `__stringIsBlank`, `__stringTrim*`,
//!   `__stringToLowerCase` / `__stringToUpperCase`.
//! - Parsing that trims Unicode whitespace (`parseI32` / `parseI64` /
//!   `parseBool`) and IEEE-754 parse / format (`parseF64` /
//!   `__f64ToString`).
//!
//! The `byteAt` primitive and the UTF-8 character-count scan it backs
//! (`length` / `indexOf` / `substring`) are runtime leaves
//! (`axle_string_byte_at` / `axle_string_char_count_prefix` in
//! `axle_runtime::marshal`), reached from `axle/text/text.axle` via
//! `@link(symbol = …)`, not a Rust shim here — the runtime already owns the
//! string layout (header + payload) those reads decode.
//!
//! Everything else — search, comparison, character-index slicing,
//! formatting, the polynomial hash, and the `StringBuilder` class —
//! lives in `axle/text/text.axle`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::fmt::{self, Write};
use core::{slice, str};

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

/// `std/text::__txtFormatDecimal(v : i64) : string` — base-10 text of a
/// signed 64-bit integer, backing `i64ToString`. Counts the digits, then
/// formats them in place into a single right-sized allocation (no scratch
/// buffer, no reversal pass, no `bytesToString` re-validation/re-copy).
#[axle_native]
fn __axle_stdlib_text___txtFormatDecimal(v: i64) -> AxleString {
    let negative = v < 0;
    let mag: u64 = v.unsigned_abs(); // correct for i64::MIN, unlike `-v`
    let digits = mag.checked_ilog10().map_or(1, |log| log as usize + 1);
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
///
/// An interior NUL is refused: an `AxleString` is NUL-terminated for the C
/// boundary, so a payload carrying one would cut that view short. `_err` is
/// the codegen-omitted placeholder; the propagation is the raise itself.
#[axle_native]
fn __axle_stdlib_text_stringFromBytes(
    buf: *const u8,
    len: i64,
    _err: *mut AxleException,
) -> AxleString {
    if buf.is_null() || len <= 0 {
        return AxleString::empty();
    }
    // SAFETY: the caller guarantees `buf` points at ≥ `len` readable
    // bytes (the buffer a libc `read` just filled); `len > 0` is checked
    // above. The bytes are copied into an owned `String`, so no aliasing
    // outlives this call.
    let slice = unsafe { slice::from_raw_parts(buf, len as usize) };
    // Fast path: already-valid UTF-8 (StringBuilder content, ASCII, a
    // text file) builds the owned string in one allocation. Only
    // genuinely invalid bytes (a binary read) pay the lossy
    // re-encoding's extra String allocation.
    match str::from_utf8(slice) {
        Ok(_) => AxleString::from_bytes(slice),
        Err(_) => AxleString::from_rust(String::from_utf8_lossy(slice).into_owned()),
    }
}

/// The **total** byte bridge the pure-Axle builders use: every byte is copied,
/// an interior NUL included, and invalid UTF-8 becomes U+FFFD as in
/// [`__axle_stdlib_text_stringFromBytes`].
///
/// It exists because the builders that derive a string from bytes they already
/// hold (a digit run, a hex alphabet, a substring of an Axle string) can never
/// produce a NUL, and routing them through the strict bridge would make the
/// whole string surface checked-throwing for a raise that cannot fire. The
/// strict bridge stays the public, validating door; this one answers the bytes
/// as given, because the length header makes them representable.
#[axle_native]
fn __axle_stdlib_text_stringFromBytesRaw(buf: *const u8, len: i64) -> AxleString {
    if buf.is_null() || len <= 0 {
        return AxleString::empty();
    }
    // SAFETY: the caller guarantees `buf` points at ≥ `len` readable bytes;
    // `len > 0` is checked above. `build` copies the payload into an owned
    // allocation, so no aliasing outlives this call.
    let slice = unsafe { slice::from_raw_parts(buf, len as usize) };
    match str::from_utf8(slice) {
        Ok(_) => AxleString::build(slice.len(), |out| out.copy_from_slice(slice)),
        Err(_) => {
            let lossy = String::from_utf8_lossy(slice);
            AxleString::build(lossy.len(), |out| out.copy_from_slice(lossy.as_bytes()))
        }
    }
}

// ─── Unicode-sensitive classification / case ────────────────

#[axle_native]
fn __axle_stdlib_text___stringIsBlank(s: AxleString) -> bool {
    s.as_str().chars().all(|c| c.is_whitespace())
}

#[axle_native]
fn __axle_stdlib_text___stringTrim(s: AxleString) -> AxleString {
    // `trim()` is a free slice (no allocation); build the result directly
    // from it instead of routing through an intermediate `String` that
    // `from_rust` would only copy again — one allocation instead of two.
    AxleString::from_bytes(s.as_str().trim().as_bytes())
}

#[axle_native]
fn __axle_stdlib_text___stringTrimStart(s: AxleString) -> AxleString {
    AxleString::from_bytes(s.as_str().trim_start().as_bytes())
}

#[axle_native]
fn __axle_stdlib_text___stringTrimEnd(s: AxleString) -> AxleString {
    AxleString::from_bytes(s.as_str().trim_end().as_bytes())
}

#[axle_native]
fn __axle_stdlib_text___stringToLowerCase(s: AxleString) -> AxleString {
    // Case folding can change the byte length (`'İ'` → `"i̇"`), so the
    // intermediate `String` is unavoidable; build the final `AxleString`
    // from its bytes so every "already have a byte slice" site stays on
    // `from_bytes` rather than splitting between it and `from_rust`.
    AxleString::from_bytes(s.as_str().to_lowercase().as_bytes())
}

#[axle_native]
fn __axle_stdlib_text___stringToUpperCase(s: AxleString) -> AxleString {
    AxleString::from_bytes(s.as_str().to_uppercase().as_bytes())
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

/// Parse unsigned decimal text after trimming Unicode whitespace. The unsigned
/// grammar takes a leading `+` and refuses a leading `-`, `-0` included.
fn parse_unsigned<T: str::FromStr>(text: &str) -> Result<T, T::Err> {
    text.trim().parse::<T>()
}

#[axle_native]
fn __axle_stdlib_text_parseU32(s: AxleString, err: *mut AxleException) -> u32 {
    match parse_unsigned::<u32>(s.as_str()) {
        Ok(v) => v,
        Err(e) => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseU32({:?}): {}", s.as_str(), e),
            );
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_text_parseU64(s: AxleString, err: *mut AxleException) -> u64 {
    match parse_unsigned::<u64>(s.as_str()) {
        Ok(v) => v,
        Err(e) => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseU64({:?}): {}", s.as_str(), e),
            );
            0
        }
    }
}

/// `f64` text, restricted to finite numbers.
///
/// Rust's parser also accepts `inf`/`NaN` and answers `1e400` with an infinity;
/// neither is a value the source can spell, so both raise `ParseException`.
/// Underflow stays: a literal too small for `f64` is zero by rounding.
#[axle_native]
fn __axle_stdlib_text_parseF64(s: AxleString, err: *mut AxleException) -> f64 {
    match s.as_str().trim().parse::<f64>() {
        Ok(v) if v.is_finite() => v,
        Ok(_) => {
            raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("parseF64({:?}): not a finite number", s.as_str()),
            );
            0.0
        }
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

/// `true` / `false` in any ASCII case, and nothing else.
#[axle_native]
fn __axle_stdlib_text_parseBool(s: AxleString, err: *mut AxleException) -> bool {
    // `to_ascii_lowercase()` would allocate a whole `String` just to compare
    // against two literals; `eq_ignore_ascii_case` compares in place.
    let t = s.as_str().trim();
    if t.eq_ignore_ascii_case("true") {
        true
    } else if t.eq_ignore_ascii_case("false") {
        false
    } else {
        raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            format!("parseBool({:?})", t),
        );
        false
    }
}

// ─── Float formatting ──────────────────────────────────────

/// A `std::fmt::Write` sink over a caller-owned stack buffer. Returns
/// `Err` the instant the payload would overflow the buffer rather than
/// truncating it, so a caller that hits the (unexpected) overflow path
/// can fall back to a representation guaranteed to fit instead of
/// silently returning a wrong value.
struct StackBuf<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Write for StackBuf<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let end = self.len + bytes.len();
        if end > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

/// `f64`'s `Display` never switches to scientific notation, so the
/// plain-decimal expansion of a value near the smallest subnormal
/// (~4.94e-324) needs on the order of 340 bytes (leading zeros after the
/// decimal point) and a value near `f64::MAX` (~1.8e308) needs on the
/// order of 310 (integer digits). 512 bytes covers both with margin.
const F64_STACK_BUF_LEN: usize = 512;

/// Stack buffer for the common case: most doubles print in well under this, so
/// the zero fill the array costs stays small.
const F64_STACK_BUF_SHORT: usize = 64;

/// Format `v` into an `N`-byte stack buffer and build the string from the
/// filled prefix, or `None` when the text does not fit.
///
/// Built through [`AxleString::build`]: `Display` of a double is digits, sign,
/// point and `inf` / `NaN` only, so the NUL scan `from_bytes` would run over the
/// result has nothing to find.
fn display_f64_in<const N: usize>(v: f64) -> Option<AxleString> {
    use core::fmt::Write as _;
    let mut stack = [0u8; N];
    let mut w = StackBuf {
        buf: &mut stack,
        len: 0,
    };
    write!(w, "{v}").ok()?;
    // Copy the filled length out and let `w` (which holds `&mut stack`)
    // fall out of use, so the `&stack[..]` read below borrows freely.
    let len = w.len;
    Some(AxleString::build(len, |out| {
        out.copy_from_slice(&stack[..len])
    }))
}

/// `std/text::__f64ToString(v : f64) : string` — IEEE-754 double formatted
/// via `Display`, backing `f64ToString`. Formats into a stack buffer (no
/// intermediate heap `String`) and builds the `AxleString` in a single
/// allocation from the filled prefix: a short buffer first, the full-range one
/// when the text is longer, and on the (never observed for a real `f64`, but
/// never assumed) overflow of both the heap-allocating `to_string()` path
/// rather than truncating the value.
#[axle_native]
fn __axle_stdlib_text___f64ToString(v: f64) -> AxleString {
    display_f64_in::<F64_STACK_BUF_SHORT>(v)
        .or_else(|| display_f64_in::<F64_STACK_BUF_LEN>(v))
        .unwrap_or_else(|| AxleString::from_rust(v.to_string()))
}

// `StringBuilder` and the byte-level string operations are pure-Axle
// in `axle/text/text.axle`.

#[cfg(test)]
mod tests {
    use std::f64::consts;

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
    fn trim_start_strips_only_leading() {
        assert_eq!(
            __axle_stdlib_text___stringTrimStart(s("  hi  ")).as_str(),
            "hi  "
        );
        assert!(__axle_stdlib_text___stringTrimStart(s("   ")).is_empty());
    }

    #[test]
    fn trim_end_strips_only_trailing() {
        assert_eq!(
            __axle_stdlib_text___stringTrimEnd(s("  hi  ")).as_str(),
            "  hi"
        );
        assert!(__axle_stdlib_text___stringTrimEnd(s("   ")).is_empty());
    }

    #[test]
    fn trim_variants_are_no_ops_on_untrimmed_input() {
        assert_eq!(__axle_stdlib_text___stringTrim(s("hi")).as_str(), "hi");
        assert!(__axle_stdlib_text___stringTrim(s("")).is_empty());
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
    fn case_conversion_handles_length_changing_folds() {
        // German sharp s uppercases to the two-letter "SS" — the byte
        // length grows, exercising the "intermediate String has a
        // different length than the source" path.
        assert_eq!(
            __axle_stdlib_text___stringToUpperCase(s("straße")).as_str(),
            "STRASSE"
        );
    }

    #[test]
    fn parse_i32_round_trip() {
        let mut e = AxleException;
        let v = __axle_stdlib_text_parseI32(s("  42 "), &mut e);
        assert_eq!(v, 42);
    }

    #[test]
    fn test_parse_unsigned_accepts_the_full_range_a_plus_sign_and_padding() {
        assert_eq!(parse_unsigned::<u32>(" 42 "), Ok(42));
        assert_eq!(parse_unsigned::<u32>("+5"), Ok(5));
        assert_eq!(parse_unsigned::<u32>("0"), Ok(0));
        assert_eq!(parse_unsigned::<u32>("00000000000000000000"), Ok(0));
        assert_eq!(parse_unsigned::<u32>("4294967295"), Ok(u32::MAX));
        assert_eq!(parse_unsigned::<u64>("18446744073709551615"), Ok(u64::MAX));
        assert_eq!(parse_unsigned::<u64>("\t7\u{a0}"), Ok(7));
    }

    #[test]
    fn test_parse_unsigned_refuses_negative_overflowing_and_malformed_text() {
        for text in ["-0", "-5", "", "   ", "4 2", "12x", "4294967296"] {
            assert!(parse_unsigned::<u32>(text).is_err(), "u32 {text:?}");
        }
        for text in ["-0", "-5", "", "18446744073709551616", "1_0"] {
            assert!(parse_unsigned::<u64>(text).is_err(), "u64 {text:?}");
        }
    }

    #[test]
    fn test_parse_unsigned_shims_return_the_parsed_value() {
        let mut e = AxleException;
        assert_eq!(__axle_stdlib_text_parseU32(s(" 42 "), &mut e), 42);
        assert_eq!(__axle_stdlib_text_parseU64(s("+9"), &mut e), 9);
    }

    #[test]
    fn test_parse_bool_accepts_the_two_literals_in_any_ascii_case() {
        let mut e = AxleException;
        assert!(__axle_stdlib_text_parseBool(s("TRUE"), &mut e));
        assert!(__axle_stdlib_text_parseBool(s("true"), &mut e));
        assert!(!__axle_stdlib_text_parseBool(s("false"), &mut e));
        assert!(!__axle_stdlib_text_parseBool(s("FALSE"), &mut e));
    }

    /// The numeric and word spellings are refused, not decoded.
    #[test]
    fn test_parse_bool_refuses_numeric_and_word_spellings() {
        for text in ["1", "0", "yes", "no", "y", "n", "on", "off"] {
            let mut e = AxleException;
            assert!(
                !__axle_stdlib_text_parseBool(s(text), &mut e),
                "{text:?} is not a boolean literal"
            );
        }
    }

    #[test]
    fn test_parse_bool_rejects_unrecognized_input() {
        let mut e = AxleException;
        // The unrecognized-input path raises `PARSE_EXCEPTION` and returns
        // `false` as the post-exception placeholder value.
        assert!(!__axle_stdlib_text_parseBool(s("x"), &mut e));
    }

    /// A float literal, its exponent form and the smallest/largest finite
    /// values parse; the unit of the check is the value, not its spelling.
    #[test]
    fn test_parse_f64_accepts_finite_numbers() {
        let mut e = AxleException;
        assert_eq!(__axle_stdlib_text_parseF64(s(" 2.5 "), &mut e), 2.5);
        assert_eq!(__axle_stdlib_text_parseF64(s("-1e3"), &mut e), -1000.0);
        assert_eq!(__axle_stdlib_text_parseF64(s("0"), &mut e), 0.0);
        assert_eq!(
            __axle_stdlib_text_parseF64(s("1.7976931348623157e308"), &mut e),
            f64::MAX
        );
    }

    /// `inf`, `NaN` and an overflowing exponent are refused.
    #[test]
    fn test_parse_f64_refuses_non_finite_spellings_and_overflow() {
        for text in ["inf", "-inf", "infinity", "NaN", "nan", "1e400", "-1e400"] {
            let mut e = AxleException;
            let v = __axle_stdlib_text_parseF64(s(text), &mut e);
            assert_eq!(v, 0.0, "{text:?} answers the post-exception placeholder");
        }
    }

    #[test]
    fn f64_to_string_matches_rust_display() {
        for v in [
            0.0f64,
            -0.0,
            1.5,
            -1.5,
            consts::PI,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            assert_eq!(
                __axle_stdlib_text___f64ToString(v).as_str(),
                v.to_string(),
                "f64ToString({v})"
            );
        }
    }

    #[test]
    fn f64_to_string_handles_smallest_subnormal() {
        // The worst case for the stack-buffer path: the smallest positive
        // subnormal needs ~324 leading zero digits after the decimal point.
        let v = 5e-324f64;
        assert_eq!(__axle_stdlib_text___f64ToString(v).as_str(), v.to_string());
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
