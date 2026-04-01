use crate::token::Token;
use logos::Lexer;

/// Parse decimal integer: 42, 1_000_000
pub fn parse_int_dec(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    slice.parse::<i64>().unwrap_or(0)
}

/// Parse hexadecimal integer: 0xFF, 0xFF_FF
pub fn parse_int_hex(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    let without_prefix = &slice[2..]; // Skip 0x
    i64::from_str_radix(without_prefix, 16).unwrap_or(0)
}

/// Parse binary integer: 0b1010, 0b1010_1010
pub fn parse_int_bin(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    let without_prefix = &slice[2..]; // Skip 0b
    i64::from_str_radix(without_prefix, 2).unwrap_or(0)
}

/// Parse octal integer: 0o77, 0o123_456
pub fn parse_int_oct(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    let without_prefix = &slice[2..]; // Skip 0o
    i64::from_str_radix(without_prefix, 8).unwrap_or(0)
}

/// Parse floating-point number: 3.14, 1.0e10, 2.5E-3
pub fn parse_float(lex: &mut Lexer<Token>) -> f64 {
    let slice = lex.slice().replace('_', "");
    slice.parse::<f64>().unwrap_or(0.0)
}

/// Parse string literal: "hello", "hello\nworld", "escaped \"quote\""
pub fn parse_string(lex: &mut Lexer<Token>) -> String {
    let slice = lex.slice();
    // Remove surrounding quotes
    let inner = &slice[1..slice.len() - 1];
    // Process escape sequences
    unescape_string(inner)
}

/// Parse character literal: 'a', '\n', '\\'
pub fn parse_char(lex: &mut Lexer<Token>) -> char {
    let slice = lex.slice();
    // Remove surrounding quotes
    let inner = &slice[1..slice.len() - 1];
    unescape_char(inner)
}

/// Parse doc comment: /// This is a doc comment
pub fn parse_doc_comment(lex: &mut Lexer<Token>) -> String {
    let slice = lex.slice();
    slice[3..].trim().to_string() // Skip "///"
}

/// Process escape sequences in strings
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
                Some('u') => {
                    // \u{XXXXXX} unicode escape
                    if chars.peek() == Some(&'{') {
                        chars.next(); // consume '{'
                        let mut hex = String::new();
                        while let Some(&ch) = chars.peek() {
                            if ch == '}' {
                                chars.next();
                                break;
                            }
                            hex.push(chars.next().unwrap());
                        }
                        if let Ok(code) = u32::from_str_radix(&hex, 16) {
                            if let Some(unicode_char) = char::from_u32(code) {
                                result.push(unicode_char);
                            } else {
                                result.push('?');
                            }
                        } else {
                            result.push('?');
                        }
                    } else {
                        result.push('?');
                    }
                }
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

/// Process escape sequences in character literals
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
            Some('u') => {
                // \u{XXXXXX} unicode escape
                if chars.peek() == Some(&'{') {
                    chars.next(); // consume '{'
                    let mut hex = String::new();
                    while let Some(&ch) = chars.peek() {
                        if ch == '}' {
                            chars.next();
                            break;
                        }
                        hex.push(chars.next().unwrap());
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        char::from_u32(code).unwrap_or('?')
                    } else {
                        '?'
                    }
                } else {
                    '?'
                }
            }
            _ => '?',
        },
        Some(c) => c,
        None => '?',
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
