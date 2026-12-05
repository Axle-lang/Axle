use std::iter::Peekable;

use logos::Lexer;

use crate::token::Token;

// === Constants ===
const PREFIX_LEN: usize = 2; // Length of 0x, 0b, 0o prefixes
const QUOTE_LEN: usize = 1; // Length of " or ' characters
const DOC_COMMENT_PREFIX_LEN: usize = 3; // Length of ///

// === Decimal/Radix Integer Parsing ===

/// The widest magnitude a source integer literal may denote.
///
/// A literal has no type of its own — the annotation it is assigned to decides
/// that, and sema range-checks it there. So the lexer's only job is to carry the
/// digits without losing them, and its only bound is the widest window any Axle
/// integer type has: `u64::MAX`.
///
/// Carried as `i128` rather than `u64` because the same payload has to hold
/// `i64::MIN` once the parser folds a leading `-`, and no 64-bit integer holds
/// both ends. Narrowing to the annotated type is sema's decision, made against
/// [`axle_common::IntKind`], and this must not pre-empt it: an `i64` payload
/// would turn `18446744073709551615` into a lex error, and a `u64` one would
/// turn `-9223372036854775808` into a wrong value.
const LITERAL_MAX: i128 = u64::MAX as i128;

/// `v` when a source literal may denote it, `Err` otherwise.
///
/// The upper bound is [`LITERAL_MAX`]; there is no lower bound to check because
/// the grammar has no negative literal — a leading `-` is a unary operator the
/// parser applies to a non-negative literal.
fn in_literal_range(v: i128) -> Result<i128, ()> {
    if v <= LITERAL_MAX {
        Ok(v)
    } else {
        Err(())
    }
}

/// Parse decimal integer: `42`, `1_000_000`
///
/// Returns `Err(())` when the digits denote more than any Axle integer type can
/// hold; logos turns that into a lex error rather than silently substituting `0`
/// (a miscompile) or truncating (worse).
pub fn parse_int_dec(lex: &mut Lexer<Token>) -> Result<i128, ()> {
    clean_numeric_string(lex.slice())
        .parse::<i128>()
        .map_err(|_| ())
        .and_then(in_literal_range)
}

/// Parse hexadecimal integer: `0xFF`, `0xFF_FF`
///
/// Returns `Err(())` on overflow (surfaced as a lex error).
pub fn parse_int_hex(lex: &mut Lexer<Token>) -> Result<i128, ()> {
    let cleaned = clean_numeric_string(lex.slice());
    i128::from_str_radix(skip_prefix(&cleaned, PREFIX_LEN), 16)
        .map_err(|_| ())
        .and_then(in_literal_range)
}

/// Parse binary integer: `0b1010`, `0b1010_1010`
///
/// Returns `Err(())` on overflow (surfaced as a lex error).
pub fn parse_int_bin(lex: &mut Lexer<Token>) -> Result<i128, ()> {
    let cleaned = clean_numeric_string(lex.slice());
    i128::from_str_radix(skip_prefix(&cleaned, PREFIX_LEN), 2)
        .map_err(|_| ())
        .and_then(in_literal_range)
}

/// Parse octal integer: `0o77`, `0o123_456`
///
/// Returns `Err(())` on overflow (surfaced as a lex error).
pub fn parse_int_oct(lex: &mut Lexer<Token>) -> Result<i128, ()> {
    let cleaned = clean_numeric_string(lex.slice());
    i128::from_str_radix(skip_prefix(&cleaned, PREFIX_LEN), 8)
        .map_err(|_| ())
        .and_then(in_literal_range)
}

// === String/Char Literal Parsing ===

/// Parse floating-point number: `3.14`, `1.0e10`, `2.5E-3`
///
/// Returns `Err(())` when the literal overflows `f64` (parses to `±inf`) or
/// underflows to zero while its mantissa is not zero (`1.0e-400`); the grammar
/// can't produce a literal `inf`/`NaN`, so either result is an out-of-range
/// literal rather than a silent `0.0` or infinity.
pub fn parse_float(lex: &mut Lexer<Token>) -> Result<f64, ()> {
    let cleaned = clean_numeric_string(lex.slice());
    match cleaned.parse::<f64>() {
        Ok(v) if v.is_finite() && !(v == 0.0 && mantissa_is_nonzero(&cleaned)) => Ok(v),
        _ => Err(()),
    }
}

/// Whether the digits before the exponent marker hold any non-zero digit.
fn mantissa_is_nonzero(float_text: &str) -> bool {
    float_text
        .chars()
        .take_while(|c| !matches!(c, 'e' | 'E'))
        .any(|c| matches!(c, '1'..='9'))
}

/// Parse string literal: `"hello"`, `"hello\nworld"`, `"escaped \"quote\""`.
/// A malformed `\u{…}` escape is a lex error rather than a silent `?`.
pub fn parse_string(lex: &mut Lexer<Token>) -> Result<String, ()> {
    let slice = lex.slice();
    let inner = unquote(slice);
    unescape_string(inner).ok_or(())
}

/// Parse character literal: `'a'`, `'\n'`, `'\\'`.
/// An escape the language does not define is a lex error rather than a
/// silent `?`.
pub fn parse_char(lex: &mut Lexer<Token>) -> Result<char, ()> {
    let slice = lex.slice();
    let inner = unquote(slice);
    unescape_char(inner).ok_or(())
}

/// Parse doc comment: `/// This is a doc comment`
pub fn parse_doc_comment(lex: &mut Lexer<Token>) -> String {
    let slice = lex.slice();
    slice
        .get(DOC_COMMENT_PREFIX_LEN..)
        .unwrap_or("")
        .trim()
        .to_string()
}

// === Internal Helper Functions ===

/// Remove numeric underscores from a numeric string.
/// E.g., `"1_000_000"` → `"1000000"`, `"0xFF_FF"` → `"0xFFFF"`
fn clean_numeric_string(s: &str) -> String {
    s.replace('_', "")
}

/// Skip first `n` characters. Used for removing prefixes like `0x`, `0b`, `0o`.
fn skip_prefix(s: &str, n: usize) -> &str {
    if s.len() > n {
        &s[n..]
    } else {
        ""
    }
}

/// Remove surrounding quote characters.
/// E.g., `"hello"` → `hello`, `'a'` → `a`
fn unquote(quoted: &str) -> &str {
    if quoted.len() >= 2 {
        &quoted[QUOTE_LEN..quoted.len() - QUOTE_LEN]
    } else {
        quoted
    }
}

/// Process escape sequences in strings.
/// Handles: `\n`, `\t`, `\r`, `\\`, `\"`, `\0`, `\u{XXXXXX}` (unicode).
/// Any other `\x` is kept as written; `None` only for a malformed `\u{…}`.
fn unescape_string(s: &str) -> Option<String> {
    let mut result = String::new();
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some('r') => result.push('\r'),
                Some('\\') => result.push('\\'),
                Some('"') => result.push('"'),
                Some('0') => result.push('\0'),
                Some('u') => result.push(parse_unicode_escape(&mut chars)?),
                Some(other) => {
                    result.push('\\');
                    result.push(other);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(c);
        }
    }
    Some(result)
}

/// Process escape sequences in character literals.
/// Handles: `\n`, `\t`, `\r`, `\\`, `\'`, `\"`, `\0`, `\u{XXXXXX}` (unicode).
/// `None` for an escape outside that set, a malformed `\u{…}` or an empty
/// literal: the lexer refuses the token rather than reading it as `?`.
fn unescape_char(s: &str) -> Option<char> {
    let mut chars = s.chars().peekable();
    match chars.next()? {
        '\\' => match chars.next()? {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            '0' => Some('\0'),
            'u' => parse_unicode_escape(&mut chars),
            _ => None,
        },
        plain => Some(plain),
    }
}

/// The inverse of the decoders above: escape `body` so that quoting it with
/// `quote` yields a literal the lexer reads back as `body`.
///
/// Encodes exactly the alphabet [`unescape_string`] and [`unescape_char`]
/// decode — `\\`, `\n`, `\t`, `\r`, `\0` and the active `quote` — and leaves
/// every other character as written, a non-ASCII one included.
pub fn escape_body(body: &str, quote: char) -> String {
    let mut out = String::with_capacity(body.len());
    for c in body.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// [`escape_body`] for the inside of a double-quoted string literal.
pub fn escape_string_body(body: &str) -> String {
    escape_body(body, '"')
}

/// Parse `\u{XXXXXX}` unicode escape sequence, consuming through the `}`.
/// `None` when a brace is missing or the digits name no Unicode scalar value.
fn parse_unicode_escape<I>(chars: &mut Peekable<I>) -> Option<char>
where
    I: Iterator<Item = char>,
{
    chars.next_if_eq(&'{')?;
    let mut hex = String::new();
    loop {
        match chars.next()? {
            '}' => break,
            digit => hex.push(digit),
        }
    }
    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unescape_string_ok(s: &str) -> String {
        unescape_string(s).expect("a well-formed string literal")
    }

    fn unescape_char_ok(s: &str) -> char {
        unescape_char(s).expect("a well-formed char literal")
    }

    #[test]
    fn test_parse_float_underflow_to_zero_is_refused() {
        assert!(crate::tokenize("1.0e-400").is_err());
    }

    #[test]
    fn test_parse_float_true_zero_is_accepted() {
        assert!(crate::tokenize("0.0").is_ok());
        assert!(crate::tokenize("0.0e5").is_ok());
    }

    #[test]
    fn test_unescape_char_unknown_escape_is_refused() {
        assert_eq!(unescape_char("\\q"), None);
        assert_eq!(unescape_char(""), None);
    }

    #[test]
    fn test_unescape_unicode_escape_malformed_is_refused() {
        assert_eq!(unescape_string("\\u{110000}"), None);
        assert_eq!(unescape_string("\\u{}"), None);
        assert_eq!(unescape_string("\\u41"), None);
        assert_eq!(unescape_string("\\u{41"), None);
        assert_eq!(unescape_char("\\u{D800}"), None);
    }

    #[test]
    fn test_escape_string_body_round_trips_through_unescape_string() {
        for text in [
            "plain",
            "a\\b",
            "line\nbreak\ttab\r",
            "say \"hi\"",
            "nul\0byte",
            "é→",
        ] {
            let escaped = escape_string_body(text);
            assert_eq!(unescape_string(&escaped).as_deref(), Some(text));
        }
    }

    #[test]
    fn test_escape_string_body_leaves_a_single_quote_alone() {
        assert_eq!(escape_string_body("it's"), "it's");
        assert_eq!(escape_string_body("\""), "\\\"");
    }

    #[test]
    fn test_escape_body_round_trips_a_char_through_unescape_char() {
        for c in ['a', '\'', '\\', '\n', '\t', '\r', '\0'] {
            let escaped = escape_body(&c.to_string(), '\'');
            assert_eq!(unescape_char(&escaped), Some(c), "{c:?}");
        }
    }

    #[test]
    fn test_unescape_string_unknown_escape_is_kept_as_written() {
        assert_eq!(unescape_string_ok("a\\qb"), "a\\qb");
    }

    #[test]
    fn test_unescape_string() {
        assert_eq!(unescape_string_ok("hello"), "hello");
        assert_eq!(unescape_string_ok("hello\\nworld"), "hello\nworld");
        assert_eq!(unescape_string_ok("tab\\there"), "tab\there");
        assert_eq!(unescape_string_ok("quote\\\"here"), "quote\"here");
        assert_eq!(unescape_string_ok("backslash\\\\here"), "backslash\\here");
    }

    #[test]
    fn test_unescape_string_unicode() {
        // Unicode escape \u{...}
        assert_eq!(unescape_string_ok("emoji\\u{1F600}"), "emoji😀");
        assert_eq!(unescape_string_ok("\\u{41}BC"), "ABC");
        assert_eq!(unescape_string_ok("\\u{0041}"), "A");
    }

    #[test]
    fn test_unescape_char() {
        assert_eq!(unescape_char_ok("a"), 'a');
        assert_eq!(unescape_char_ok("\\n"), '\n');
        assert_eq!(unescape_char_ok("\\t"), '\t');
        assert_eq!(unescape_char_ok("\\'"), '\'');
        assert_eq!(unescape_char_ok("\\\\"), '\\');
    }

    #[test]
    fn test_unescape_char_unicode() {
        // Unicode escape in char
        assert_eq!(unescape_char_ok("\\u{41}"), 'A');
        assert_eq!(unescape_char_ok("\\u{0041}"), 'A');
        assert_eq!(unescape_char_ok("\\u{1F600}"), '😀');
    }

    #[test]
    fn test_unescape_string_escape_sequences() {
        assert_eq!(unescape_string_ok("\\0"), "\0");
        assert_eq!(unescape_string_ok("\\r"), "\r");
        assert_eq!(unescape_string_ok("hello\\r\\nworld"), "hello\r\nworld");
    }
}
