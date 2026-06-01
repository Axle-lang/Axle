//! `std/encoding` — hex / base64 encoders & decoders.
//!
//! Pure-Rust implementations (no external crate). Operates on
//! `AxleString` carrying UTF-8 bytes — covers the
//! "encode this text" / "decode this token back to text" path.
//! A byte-array overload lands when the array-FFI convention is
//! settled.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

fn raise(_err: *mut AxleException, class: &'static str, msg: String) -> AxleString {
    // _err is unused — codegen omits the out-param; propagation
    // flows through AxleException::raise → axle_native_throw.
    AxleException::raise(class, &msg);
    AxleString::empty()
}

// ─── Hex ────────────────────────────────────────────────────

const HEX: &[u8; 16] = b"0123456789abcdef";

#[axle_native]
fn __axle_stdlib_encoding_hexEncode(s: AxleString) -> AxleString {
    let bytes = s.as_str().as_bytes();
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    AxleString::from_rust(out)
}

fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[axle_native]
fn __axle_stdlib_encoding_hexDecode(s: AxleString, err: *mut AxleException) -> AxleString {
    let view = s.as_str().as_bytes();
    if !view.len().is_multiple_of(2) {
        return raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            format!("hexDecode: odd length {}", view.len()),
        );
    }
    let mut out = Vec::with_capacity(view.len() / 2);
    for pair in view.chunks_exact(2) {
        let (Some(hi), Some(lo)) = (hex_nibble(pair[0]), hex_nibble(pair[1])) else {
            return raise(
                err,
                exception_class_name::PARSE_EXCEPTION,
                format!("hexDecode: invalid byte {:?}", pair),
            );
        };
        out.push((hi << 4) | lo);
    }
    match String::from_utf8(out) {
        Ok(s) => AxleString::from_rust(s),
        Err(e) => raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            format!("hexDecode: invalid UTF-8: {}", e),
        ),
    }
}

// ─── Base64 ─────────────────────────────────────────────────

const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64_encode(input: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(alphabet[((n >> 18) & 0x3f) as usize] as char);
        out.push(alphabet[((n >> 12) & 0x3f) as usize] as char);
        out.push(alphabet[((n >> 6) & 0x3f) as usize] as char);
        out.push(alphabet[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(alphabet[((n >> 18) & 0x3f) as usize] as char);
        out.push(alphabet[((n >> 12) & 0x3f) as usize] as char);
        if pad {
            out.push_str("==");
        }
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(alphabet[((n >> 18) & 0x3f) as usize] as char);
        out.push(alphabet[((n >> 12) & 0x3f) as usize] as char);
        out.push(alphabet[((n >> 6) & 0x3f) as usize] as char);
        if pad {
            out.push('=');
        }
    }
    out
}

fn b64_value(c: u8, alphabet: &[u8; 64]) -> Option<u8> {
    alphabet.iter().position(|&b| b == c).map(|p| p as u8)
}

fn b64_decode(input: &[u8], alphabet: &[u8; 64]) -> Option<Vec<u8>> {
    // Strip optional padding and any whitespace.
    let cleaned: Vec<u8> = input
        .iter()
        .copied()
        .filter(|&b| !b.is_ascii_whitespace() && b != b'=')
        .collect();
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut i = 0;
    while i + 4 <= cleaned.len() {
        let v0 = b64_value(cleaned[i], alphabet)?;
        let v1 = b64_value(cleaned[i + 1], alphabet)?;
        let v2 = b64_value(cleaned[i + 2], alphabet)?;
        let v3 = b64_value(cleaned[i + 3], alphabet)?;
        let n = ((v0 as u32) << 18) | ((v1 as u32) << 12) | ((v2 as u32) << 6) | (v3 as u32);
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
        i += 4;
    }
    let rem = cleaned.len() - i;
    if rem == 2 {
        let v0 = b64_value(cleaned[i], alphabet)?;
        let v1 = b64_value(cleaned[i + 1], alphabet)?;
        let n = ((v0 as u32) << 18) | ((v1 as u32) << 12);
        out.push((n >> 16) as u8);
    } else if rem == 3 {
        let v0 = b64_value(cleaned[i], alphabet)?;
        let v1 = b64_value(cleaned[i + 1], alphabet)?;
        let v2 = b64_value(cleaned[i + 2], alphabet)?;
        let n = ((v0 as u32) << 18) | ((v1 as u32) << 12) | ((v2 as u32) << 6);
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
    } else if rem == 1 {
        return None; // dangling byte — invalid base64
    }
    Some(out)
}

#[axle_native]
fn __axle_stdlib_encoding_base64Encode(s: AxleString) -> AxleString {
    AxleString::from_rust(b64_encode(s.as_str().as_bytes(), B64_STD, true))
}

#[axle_native]
fn __axle_stdlib_encoding_base64Decode(s: AxleString, err: *mut AxleException) -> AxleString {
    let Some(bytes) = b64_decode(s.as_str().as_bytes(), B64_STD) else {
        return raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            "base64Decode: invalid input".to_string(),
        );
    };
    match String::from_utf8(bytes) {
        Ok(s) => AxleString::from_rust(s),
        Err(e) => raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            format!("base64Decode: invalid UTF-8: {}", e),
        ),
    }
}

#[axle_native]
fn __axle_stdlib_encoding_base64UrlEncode(s: AxleString) -> AxleString {
    AxleString::from_rust(b64_encode(s.as_str().as_bytes(), B64_URL, false))
}

#[axle_native]
fn __axle_stdlib_encoding_base64UrlDecode(s: AxleString, err: *mut AxleException) -> AxleString {
    let Some(bytes) = b64_decode(s.as_str().as_bytes(), B64_URL) else {
        return raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            "base64UrlDecode: invalid input".to_string(),
        );
    };
    match String::from_utf8(bytes) {
        Ok(s) => AxleString::from_rust(s),
        Err(e) => raise(
            err,
            exception_class_name::PARSE_EXCEPTION,
            format!("base64UrlDecode: invalid UTF-8: {}", e),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn hex_round_trip_ascii() {
        let mut e = AxleException;
        let h = __axle_stdlib_encoding_hexEncode(s("hello"));
        assert_eq!(h.as_str(), "68656c6c6f");
        let back = __axle_stdlib_encoding_hexDecode(s("68656c6c6f"), &mut e);
        assert_eq!(back.as_str(), "hello");
    }

    #[test]
    fn hex_decode_rejects_odd_length() {
        let mut e = AxleException;
        let _ = __axle_stdlib_encoding_hexDecode(s("abc"), &mut e);
        assert_eq!(
            AxleException::last_raised().expect("expected throw").0,
            exception_class_name::PARSE_EXCEPTION
        );
    }

    #[test]
    fn base64_known_vectors() {
        // RFC 4648 examples.
        assert_eq!(__axle_stdlib_encoding_base64Encode(s("")).as_str(), "");
        assert_eq!(__axle_stdlib_encoding_base64Encode(s("f")).as_str(), "Zg==");
        assert_eq!(
            __axle_stdlib_encoding_base64Encode(s("fo")).as_str(),
            "Zm8="
        );
        assert_eq!(
            __axle_stdlib_encoding_base64Encode(s("foo")).as_str(),
            "Zm9v"
        );
        assert_eq!(
            __axle_stdlib_encoding_base64Encode(s("foob")).as_str(),
            "Zm9vYg=="
        );
        assert_eq!(
            __axle_stdlib_encoding_base64Encode(s("fooba")).as_str(),
            "Zm9vYmE="
        );
    }

    #[test]
    fn base64_decode_round_trip() {
        let mut e = AxleException;
        for input in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            let enc = __axle_stdlib_encoding_base64Encode(s(input));
            let back = __axle_stdlib_encoding_base64Decode(s(enc.as_str()), &mut e);
            assert_eq!(back.as_str(), input, "round-trip failed for {:?}", input);
        }
    }

    #[test]
    fn base64_url_safe_no_padding() {
        let enc = __axle_stdlib_encoding_base64UrlEncode(s("foo"));
        assert!(!enc.as_str().contains('='));
        assert!(!enc.as_str().contains('+'));
        assert!(!enc.as_str().contains('/'));
    }
}
