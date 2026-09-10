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
/// Returns `Err(())` when the literal overflows `f64` (parses to `±inf`);
/// the grammar can't produce a literal `inf`/`NaN`, so a non-finite result
/// is always an out-of-range literal rather than a silent `0.0`.
pub fn parse_float(lex: &mut Lexer<Token>) -> Result<f64, ()> {
    match clean_numeric_string(lex.slice()).parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(()),
    }
}

/// Parse string literal: `"hello"`, `"hello\nworld"`, `"escaped \"quote\""`
pub fn parse_string(lex: &mut Lexer<Token>) -> String {
    let slice = lex.slice();
    let inner = unquote(slice);
    unescape_string(inner)
}

/// Parse character literal: `'a'`, `'\n'`, `'\\'`
pub fn parse_char(lex: &mut Lexer<Token>) -> char {
    let slice = lex.slice();
    let inner = unquote(slice);
    unescape_char(inner)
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
/// Handles: `\n`, `\t`, `\r`, `\\`, `\"`, `\0`, `\u{XXXXXX}` (unicode)
fn unescape_string(s: &str) -> String {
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
                Some('u') => result.push(parse_unicode_escape(&mut chars)),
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
    result
}

/// Process escape sequences in character literals.
/// Handles: `\n`, `\t`, `\r`, `\\`, `\'`, `\0`, `\u{XXXXXX}` (unicode)
fn unescape_char(s: &str) -> char {
    let mut chars = s.chars().peekable();
    match chars.next() {
        Some('\\') => match chars.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('\\') => '\\',
            Some('\'') => '\'',
            Some('0') => '\0',
            Some('u') => parse_unicode_escape(&mut chars),
            _ => '?',
        },
        Some(c) => c,
        None => '?',
    }
}

/// Parse `\u{XXXXXX}` unicode escape sequence.
/// Consumes characters from the iterator until `}` is found.
/// Returns the resulting unicode character, or `'?'` if invalid.
fn parse_unicode_escape<I>(chars: &mut Peekable<I>) -> char
where
    I: Iterator<Item = char>,
{
    if chars.peek() == Some(&'{') {
        chars.next(); // consume '{'
        let mut hex = String::new();
        while let Some(&ch) = chars.peek() {
            if ch == '}' {
                chars.next();
                break;
            }
            if let Some(c) = chars.next() {
                hex.push(c);
            }
        }
        u32::from_str_radix(&hex, 16)
            .ok()
            .and_then(char::from_u32)
            .unwrap_or('?')
    } else {
        '?'
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unescape_string() {
        assert_eq!(unescape_string("hello"), "hello");
        assert_eq!(unescape_string("hello\\nworld"), "hello\nworld");
        assert_eq!(unescape_string("tab\\there"), "tab\there");
        assert_eq!(unescape_string("quote\\\"here"), "quote\"here");
        assert_eq!(unescape_string("backslash\\\\here"), "backslash\\here");
    }

    #[test]
    fn test_unescape_string_unicode() {
        // Unicode escape \u{...}
        assert_eq!(unescape_string("emoji\\u{1F600}"), "emoji😀");
        assert_eq!(unescape_string("\\u{41}BC"), "ABC");
        assert_eq!(unescape_string("\\u{0041}"), "A");
    }

    #[test]
    fn test_unescape_char() {
        assert_eq!(unescape_char("a"), 'a');
        assert_eq!(unescape_char("\\n"), '\n');
        assert_eq!(unescape_char("\\t"), '\t');
        assert_eq!(unescape_char("\\'"), '\'');
        assert_eq!(unescape_char("\\\\"), '\\');
    }

    #[test]
    fn test_unescape_char_unicode() {
        // Unicode escape in char
        assert_eq!(unescape_char("\\u{41}"), 'A');
        assert_eq!(unescape_char("\\u{0041}"), 'A');
        assert_eq!(unescape_char("\\u{1F600}"), '😀');
    }

    #[test]
    fn test_unescape_string_escape_sequences() {
        assert_eq!(unescape_string("\\0"), "\0");
        assert_eq!(unescape_string("\\r"), "\r");
        assert_eq!(unescape_string("hello\\r\\nworld"), "hello\r\nworld");
    }
}
