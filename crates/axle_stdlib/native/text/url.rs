//! `std/url` — percent-encoding + minimal component extraction.
//!
//! Pure-Rust impl (no `url` / `percent-encoding` dep). Sufficient
//! for the standard "encode this query parameter" / "pull the
//! host out of a config string" cases.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

fn raise(_err: *mut AxleException, msg: String) -> AxleString {
    // _err is unused — codegen omits the out-param; propagation
    // flows through AxleException::raise → axle_native_throw.
    AxleException::raise(exception_class_name::PARSE_EXCEPTION, &msg);
    AxleString::empty()
}

fn is_unreserved(b: u8) -> bool {
    matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~')
}

fn pct_encode(input: &str, plus_for_space: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if is_unreserved(b) {
            out.push(b as char);
        } else if plus_for_space && b == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push_str(&format!("{:02X}", b));
        }
    }
    out
}

fn pct_decode(input: &str, plus_is_space: bool) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = hex_val(bytes[i + 1])?;
                let lo = hex_val(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[axle_native]
fn __axle_stdlib_url_urlEncode(s: AxleString) -> AxleString {
    AxleString::from_rust(pct_encode(s.as_str(), false))
}

#[axle_native]
fn __axle_stdlib_url_urlDecode(s: AxleString, err: *mut AxleException) -> AxleString {
    match pct_decode(s.as_str(), false) {
        Some(v) => AxleString::from_rust(v),
        None => raise(err, format!("urlDecode: malformed input {:?}", s.as_str())),
    }
}

#[axle_native]
fn __axle_stdlib_url_urlEncodeForm(s: AxleString) -> AxleString {
    AxleString::from_rust(pct_encode(s.as_str(), true))
}

#[axle_native]
fn __axle_stdlib_url_urlDecodeForm(s: AxleString, err: *mut AxleException) -> AxleString {
    match pct_decode(s.as_str(), true) {
        Some(v) => AxleString::from_rust(v),
        None => raise(err, format!("urlDecodeForm: malformed {:?}", s.as_str())),
    }
}

// ─── Component extraction ──────────────────────────────────

/// Internal split: (scheme, rest_after_scheme).
fn split_scheme(url: &str) -> (Option<&str>, &str) {
    if let Some(idx) = url.find(':') {
        let head = &url[..idx];
        if !head.is_empty()
            && head
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return (Some(head), &url[idx + 1..]);
        }
    }
    (None, url)
}

fn split_authority(after_scheme: &str) -> (Option<&str>, &str) {
    if let Some(rest) = after_scheme.strip_prefix("//") {
        // Authority ends at the next '/', '?', or '#'.
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        return (Some(&rest[..end]), &rest[end..]);
    }
    (None, after_scheme)
}

#[axle_native]
fn __axle_stdlib_url_urlScheme(url: AxleString) -> AxleString {
    let (s, _) = split_scheme(url.as_str());
    AxleString::from_rust(s.unwrap_or("").to_string())
}

#[axle_native]
fn __axle_stdlib_url_urlHost(url: AxleString) -> AxleString {
    let (_, after) = split_scheme(url.as_str());
    let (auth, _) = split_authority(after);
    let auth = auth.unwrap_or("");
    // Strip userinfo (`user:pass@`) and port (`:1234`).
    let after_user = auth.rsplit('@').next().unwrap_or(auth);
    let host = after_user.split(':').next().unwrap_or(after_user);
    AxleString::from_rust(host.to_string())
}

#[axle_native]
fn __axle_stdlib_url_urlPort(url: AxleString) -> i32 {
    let (_, after) = split_scheme(url.as_str());
    let (auth, _) = split_authority(after);
    let auth = auth.unwrap_or("");
    let after_user = auth.rsplit('@').next().unwrap_or(auth);
    after_user
        .rsplit(':')
        .next()
        .and_then(|p| p.parse::<i32>().ok())
        .filter(|_| after_user.contains(':'))
        .unwrap_or(-1)
}

#[axle_native]
fn __axle_stdlib_url_urlPath(url: AxleString) -> AxleString {
    let (_, after) = split_scheme(url.as_str());
    let (_, rest) = split_authority(after);
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    AxleString::from_rust(rest[..path_end].to_string())
}

#[axle_native]
fn __axle_stdlib_url_urlQuery(url: AxleString) -> AxleString {
    let s = url.as_str();
    let q = match s.find('?') {
        Some(i) => {
            let tail = &s[i + 1..];
            let end = tail.find('#').unwrap_or(tail.len());
            tail[..end].to_string()
        }
        None => String::new(),
    };
    AxleString::from_rust(q)
}

#[axle_native]
fn __axle_stdlib_url_urlFragment(url: AxleString) -> AxleString {
    let s = url.as_str();
    let f = match s.find('#') {
        Some(i) => s[i + 1..].to_string(),
        None => String::new(),
    };
    AxleString::from_rust(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn encode_unreserved_passthrough() {
        assert_eq!(
            __axle_stdlib_url_urlEncode(s("Hello-World_2.0~")).as_str(),
            "Hello-World_2.0~"
        );
    }

    #[test]
    fn encode_space_uses_percent_20() {
        assert_eq!(__axle_stdlib_url_urlEncode(s("a b")).as_str(), "a%20b");
    }

    #[test]
    fn form_encode_uses_plus_for_space() {
        assert_eq!(__axle_stdlib_url_urlEncodeForm(s("a b")).as_str(), "a+b");
    }

    #[test]
    fn decode_round_trip() {
        let mut e = AxleException;
        let enc = __axle_stdlib_url_urlEncode(s("hello world!"));
        let dec = __axle_stdlib_url_urlDecode(s(enc.as_str()), &mut e);
        assert_eq!(dec.as_str(), "hello world!");
    }

    #[test]
    fn full_url_decomposition() {
        let u = s("https://user:pass@example.com:8443/api/v1?k=v&x=y#frag");
        assert_eq!(__axle_stdlib_url_urlScheme(s(u.as_str())).as_str(), "https");
        assert_eq!(
            __axle_stdlib_url_urlHost(s(u.as_str())).as_str(),
            "example.com"
        );
        assert_eq!(__axle_stdlib_url_urlPort(s(u.as_str())), 8443);
        assert_eq!(__axle_stdlib_url_urlPath(s(u.as_str())).as_str(), "/api/v1");
        assert_eq!(
            __axle_stdlib_url_urlQuery(s(u.as_str())).as_str(),
            "k=v&x=y"
        );
        assert_eq!(
            __axle_stdlib_url_urlFragment(s(u.as_str())).as_str(),
            "frag"
        );
    }

    #[test]
    fn missing_port_returns_minus_one() {
        let u = s("https://example.com/path");
        assert_eq!(__axle_stdlib_url_urlPort(s(u.as_str())), -1);
    }
}
