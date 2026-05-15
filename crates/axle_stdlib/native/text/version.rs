//! `std/version` — strict SemVer 2.0.0.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

#[derive(Debug)]
struct SemVer {
    major: u32,
    minor: u32,
    patch: u32,
    pre: String,
    build: String,
}

fn parse_numeric_id(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None; // SemVer rejects leading zeros on numeric IDs.
    }
    s.parse::<u32>().ok()
}

fn is_alnum_dash(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

fn parse(input: &str) -> Option<SemVer> {
    // Optional leading 'v' is rejected — SemVer 2 forbids it. Some
    // ecosystems allow it; if needed, callers strip it themselves.
    // Split off build metadata first: anything after '+'.
    let (head, build) = match input.find('+') {
        Some(i) => (&input[..i], input[i + 1..].to_string()),
        None => (input, String::new()),
    };
    if !build.is_empty() {
        // Build metadata is a series of dot-separated alphanumeric
        // identifiers.
        for ident in build.split('.') {
            if ident.is_empty() || !ident.chars().all(is_alnum_dash) {
                return None;
            }
        }
    }

    let (numeric, pre) = match head.find('-') {
        Some(i) => (&head[..i], head[i + 1..].to_string()),
        None => (head, String::new()),
    };
    // A trailing `-` with no prerelease body is malformed.
    if head.contains('-') && pre.is_empty() {
        return None;
    }
    if !pre.is_empty() {
        for ident in pre.split('.') {
            if ident.is_empty() || !ident.chars().all(is_alnum_dash) {
                return None;
            }
            // Numeric prerelease ID forbids leading zero (unless 0 itself).
            if ident.chars().all(|c| c.is_ascii_digit())
                && ident.len() > 1
                && ident.starts_with('0')
            {
                return None;
            }
        }
    }

    let parts: Vec<&str> = numeric.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    Some(SemVer {
        major: parse_numeric_id(parts[0])?,
        minor: parse_numeric_id(parts[1])?,
        patch: parse_numeric_id(parts[2])?,
        pre,
        build,
    })
}

#[axle_native]
fn __axle_stdlib_version_versionIsValid(v: AxleString) -> bool {
    parse(v.as_str()).is_some()
}

#[axle_native]
fn __axle_stdlib_version_versionMajor(v: AxleString, _err: *mut AxleException) -> i32 {
    match parse(v.as_str()) {
        Some(sv) => sv.major as i32,
        None => {
            AxleException::parse_exception(&format!("versionMajor: invalid {:?}", v.as_str()));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_version_versionMinor(v: AxleString, _err: *mut AxleException) -> i32 {
    match parse(v.as_str()) {
        Some(sv) => sv.minor as i32,
        None => {
            AxleException::parse_exception(&format!("versionMinor: invalid {:?}", v.as_str()));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_version_versionPatch(v: AxleString, _err: *mut AxleException) -> i32 {
    match parse(v.as_str()) {
        Some(sv) => sv.patch as i32,
        None => {
            AxleException::parse_exception(&format!("versionPatch: invalid {:?}", v.as_str()));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_version_versionPrerelease(v: AxleString, _err: *mut AxleException) -> AxleString {
    match parse(v.as_str()) {
        Some(sv) => AxleString::from_rust(sv.pre),
        None => {
            AxleException::parse_exception(&format!("versionPrerelease: invalid {:?}", v.as_str()));
            AxleString::empty()
        }
    }
}

#[axle_native]
fn __axle_stdlib_version_versionBuild(v: AxleString, _err: *mut AxleException) -> AxleString {
    match parse(v.as_str()) {
        Some(sv) => AxleString::from_rust(sv.build),
        None => {
            AxleException::parse_exception(&format!("versionBuild: invalid {:?}", v.as_str()));
            AxleString::empty()
        }
    }
}

fn cmp_pre_id(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let a_num = a.chars().all(|c| c.is_ascii_digit());
    let b_num = b.chars().all(|c| c.is_ascii_digit());
    match (a_num, b_num) {
        (true, true) => {
            let ai: u64 = a.parse().unwrap_or(0);
            let bi: u64 = b.parse().unwrap_or(0);
            ai.cmp(&bi)
        }
        (true, false) => Less, // numeric < alphanumeric
        (false, true) => Greater,
        (false, false) => a.cmp(b),
    }
}

fn cmp(a: &SemVer, b: &SemVer) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let main = (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch));
    if main != Equal {
        return main;
    }
    // Pre-release rules: a version with no prerelease > one with prerelease.
    match (a.pre.is_empty(), b.pre.is_empty()) {
        (true, true) => Equal,
        (true, false) => Greater,
        (false, true) => Less,
        (false, false) => {
            let mut ai = a.pre.split('.');
            let mut bi = b.pre.split('.');
            loop {
                match (ai.next(), bi.next()) {
                    (Some(x), Some(y)) => {
                        let o = cmp_pre_id(x, y);
                        if o != Equal {
                            return o;
                        }
                    }
                    (Some(_), None) => return Greater,
                    (None, Some(_)) => return Less,
                    (None, None) => return Equal,
                }
            }
        }
    }
}

#[axle_native]
fn __axle_stdlib_version_versionCompare(
    a: AxleString,
    b: AxleString,
    _err: *mut AxleException,
) -> i32 {
    let (Some(av), Some(bv)) = (parse(a.as_str()), parse(b.as_str())) else {
        AxleException::parse_exception(&format!(
            "versionCompare: invalid {:?} or {:?}",
            a.as_str(),
            b.as_str()
        ));
        return 0;
    };
    use std::cmp::Ordering::*;
    match cmp(&av, &bv) {
        Less => -1,
        Equal => 0,
        Greater => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn validate_canonical_forms() {
        assert!(__axle_stdlib_version_versionIsValid(s("1.0.0")));
        assert!(__axle_stdlib_version_versionIsValid(s("0.0.0")));
        assert!(__axle_stdlib_version_versionIsValid(s("1.2.3-alpha.1")));
        assert!(__axle_stdlib_version_versionIsValid(s("1.0.0+build.7")));
        assert!(__axle_stdlib_version_versionIsValid(s(
            "1.0.0-rc.1+sha.abc"
        )));
    }

    #[test]
    fn validate_rejects_garbage() {
        assert!(!__axle_stdlib_version_versionIsValid(s("1.0")));
        assert!(!__axle_stdlib_version_versionIsValid(s("v1.0.0"))); // leading v
        assert!(!__axle_stdlib_version_versionIsValid(s("01.0.0"))); // leading zero
        assert!(!__axle_stdlib_version_versionIsValid(s("1.0.0-")));
        assert!(!__axle_stdlib_version_versionIsValid(s("")));
    }

    #[test]
    fn compare_releases() {
        let mut e = AxleException;
        assert_eq!(
            __axle_stdlib_version_versionCompare(s("1.0.0"), s("1.0.1"), &mut e),
            -1
        );
        assert_eq!(
            __axle_stdlib_version_versionCompare(s("1.2.3"), s("1.2.3"), &mut e),
            0
        );
        assert_eq!(
            __axle_stdlib_version_versionCompare(s("2.0.0"), s("1.99.99"), &mut e),
            1
        );
    }

    #[test]
    fn prerelease_orders_before_release() {
        let mut e = AxleException;
        assert_eq!(
            __axle_stdlib_version_versionCompare(s("1.0.0-alpha"), s("1.0.0"), &mut e),
            -1
        );
        assert_eq!(
            __axle_stdlib_version_versionCompare(s("1.0.0-alpha.1"), s("1.0.0-alpha.2"), &mut e),
            -1
        );
        // Numeric vs alphanumeric: numeric is lower.
        assert_eq!(
            __axle_stdlib_version_versionCompare(s("1.0.0-1"), s("1.0.0-alpha"), &mut e),
            -1
        );
    }

    #[test]
    fn component_extractors() {
        let mut e = AxleException;
        let v = s("1.2.3-alpha.4+sha.abc");
        assert_eq!(__axle_stdlib_version_versionMajor(s(v.as_str()), &mut e), 1);
        assert_eq!(__axle_stdlib_version_versionMinor(s(v.as_str()), &mut e), 2);
        assert_eq!(__axle_stdlib_version_versionPatch(s(v.as_str()), &mut e), 3);
        assert_eq!(
            __axle_stdlib_version_versionPrerelease(s(v.as_str()), &mut e).as_str(),
            "alpha.4"
        );
        assert_eq!(
            __axle_stdlib_version_versionBuild(s(v.as_str()), &mut e).as_str(),
            "sha.abc"
        );
    }
}
