//! `std/ascii` — ASCII char predicates and case folding.
//!
//! Inputs outside the ASCII range return `false` from every
//! predicate; case folding is identity for non-ASCII codepoints.

use axle_stdlib_macros::axle_native;

fn as_ascii_byte(c: i32) -> Option<u8> {
    if (0..=0x7f).contains(&c) {
        Some(c as u8)
    } else {
        None
    }
}

#[axle_native]
fn __axle_stdlib_ascii_isAscii(c: i32) -> bool {
    (0..=0x7f).contains(&c)
}

#[axle_native]
fn __axle_stdlib_ascii_isAlpha(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_alphabetic())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isDigit(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_digit())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isAlphanumeric(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_alphanumeric())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isWhitespace(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_whitespace())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isUpper(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_uppercase())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isLower(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_lowercase())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isPunctuation(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_punctuation())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isControl(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_control())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isHexDigit(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| b.is_ascii_hexdigit())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_isPrintable(c: i32) -> bool {
    as_ascii_byte(c)
        .map(|b| (0x20..=0x7e).contains(&b))
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_ascii_toUpperAscii(c: i32) -> i32 {
    match as_ascii_byte(c) {
        Some(b) => b.to_ascii_uppercase() as i32,
        None => c,
    }
}

#[axle_native]
fn __axle_stdlib_ascii_toLowerAscii(c: i32) -> i32 {
    match as_ascii_byte(c) {
        Some(b) => b.to_ascii_lowercase() as i32,
        None => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_classifies_only_letters() {
        assert!(__axle_stdlib_ascii_isAlpha(b'a' as i32));
        assert!(__axle_stdlib_ascii_isAlpha(b'Z' as i32));
        assert!(!__axle_stdlib_ascii_isAlpha(b'5' as i32));
        assert!(!__axle_stdlib_ascii_isAlpha(0xe9)); // é
    }

    #[test]
    fn case_fold_round_trip() {
        assert_eq!(__axle_stdlib_ascii_toUpperAscii(b'a' as i32), b'A' as i32);
        assert_eq!(__axle_stdlib_ascii_toLowerAscii(b'Z' as i32), b'z' as i32);
        // Non-letter passes through.
        assert_eq!(__axle_stdlib_ascii_toUpperAscii(b'5' as i32), b'5' as i32);
        // Out-of-range char passes through.
        assert_eq!(__axle_stdlib_ascii_toUpperAscii(0xe9), 0xe9);
    }

    #[test]
    fn hex_digit_accepts_both_cases() {
        assert!(__axle_stdlib_ascii_isHexDigit(b'0' as i32));
        assert!(__axle_stdlib_ascii_isHexDigit(b'a' as i32));
        assert!(__axle_stdlib_ascii_isHexDigit(b'F' as i32));
        assert!(!__axle_stdlib_ascii_isHexDigit(b'g' as i32));
    }

    #[test]
    fn printable_excludes_controls() {
        assert!(__axle_stdlib_ascii_isPrintable(b' ' as i32));
        assert!(__axle_stdlib_ascii_isPrintable(b'~' as i32));
        assert!(!__axle_stdlib_ascii_isPrintable(b'\n' as i32));
        assert!(!__axle_stdlib_ascii_isPrintable(0x7f));
    }
}
