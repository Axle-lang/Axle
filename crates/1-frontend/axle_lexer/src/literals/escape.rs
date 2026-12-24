//! Escapes: the table that reads them, and the one that writes them.
//!
//! The two are inverses: whatever [`escape_body`] writes, [`decode`] reads back.
//! A printer re-quoting a literal and the lexer share this file so that they
//! cannot disagree.

use crate::refusal::{Reason, Refusal};

/// What starts an escape.
const BACKSLASH: char = '\\';

/// What surrounds a character's code in `\u{…}`.
const CODE_OPEN: &str = "\\u{";
const CODE_CLOSE: char = '}';

/// What stands around a literal. It decides which quote its text may escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quote {
    /// `"…"`
    Double,
    /// `` `…` ``
    Backtick,
    /// `'…'`
    Single,
}

impl Quote {
    /// The character a backslash and `letter` stand for between these quotes.
    fn escaped(self, letter: char) -> Option<char> {
        match (self, letter) {
            (_, 'n') => Some('\n'),
            (_, 't') => Some('\t'),
            (_, 'r') => Some('\r'),
            (_, '0') => Some('\0'),
            (_, BACKSLASH | '"') | (Self::Single, '\'') => Some(letter),
            _ => None,
        }
    }
}

/// One escape, read.
struct Escape {
    character: char,
    /// How many bytes it is written with, the backslash included.
    len: usize,
}

impl Escape {
    /// The escape `written` starts with.
    fn read(written: &str, quote: Quote) -> Result<Self, Refusal> {
        let letter = written.chars().nth(1).unwrap_or_default();
        if letter == 'u' {
            return Self::read_code(written);
        }
        let len = BACKSLASH.len_utf8() + letter.len_utf8();
        match quote.escaped(letter) {
            Some(character) => Ok(Self { character, len }),
            None => Err(Refusal::at(Reason::UnknownEscape, 0..len)),
        }
    }

    /// `\u{…}`: a character by its code, written in hexadecimal digits alone.
    fn read_code(written: &str) -> Result<Self, Refusal> {
        let len = code_len(written);
        written[..len]
            .strip_prefix(CODE_OPEN)
            .and_then(|code| code.strip_suffix(CODE_CLOSE))
            .filter(|code| code.bytes().all(|digit| digit.is_ascii_hexdigit()))
            .and_then(|code| u32::from_str_radix(code, 16).ok())
            .and_then(char::from_u32)
            .map(|character| Self { character, len })
            .ok_or_else(|| Refusal::at(Reason::MalformedUnicodeEscape, 0..len))
    }
}

/// How much of `written`, which starts with `\u`, the escape takes: through its
/// `}` when one closes it before the word ends, else the `\u` alone.
fn code_len(written: &str) -> usize {
    let end_of_word = |c: char| c.is_whitespace() || matches!(c, CODE_CLOSE | BACKSLASH);
    match written[1..].find(end_of_word) {
        Some(end) if written[1 + end..].starts_with(CODE_CLOSE) => 1 + end + CODE_CLOSE.len_utf8(),
        _ => "\\u".len(),
    }
}

/// The text `body` stands for, `body` being what is written between `quote`s.
///
/// # Errors
///
/// The first escape that means nothing, placed from the start of `body`.
pub fn decode(body: &str, quote: Quote) -> Result<String, Refusal> {
    let mut text = String::with_capacity(body.len());
    let mut at = 0;
    while let Some(plain) = body[at..].find(BACKSLASH) {
        text.push_str(&body[at..at + plain]);
        at += plain;
        let escape = Escape::read(&body[at..], quote).map_err(|refusal| refusal.moved_by(at))?;
        text.push(escape.character);
        at += escape.len;
    }
    text.push_str(&body[at..]);
    Ok(text)
}

/// Write `body` so that quoting it with `quote` gives a literal that reads back
/// as `body`. A character no escape stands for is left as it is.
pub fn escape_body(body: &str, quote: char) -> String {
    let mut out = String::with_capacity(body.len());
    for character in body.chars() {
        match character {
            BACKSLASH => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            _ if character == quote => out.extend([BACKSLASH, character]),
            _ => out.push(character),
        }
    }
    out
}

/// [`escape_body`] for the inside of a double-quoted string literal.
pub fn escape_string_body(body: &str) -> String {
    escape_body(body, '"')
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUOTES: [Quote; 3] = [Quote::Double, Quote::Backtick, Quote::Single];

    /// The bytes of `body` its first bad escape covers, and what is wrong.
    fn refused(body: &str, quote: Quote) -> (&str, Reason) {
        let refusal = decode(body, quote).expect_err("a bad escape");
        let at = refusal.at.expect("an escape is placed");
        (&body[at], refusal.reason)
    }

    #[test]
    fn test_decode_reads_the_escapes_every_literal_shares() {
        for quote in QUOTES {
            let read = decode(r#"a\n\t\r\0\\\"\u{41}\u{1F600}é"#, quote);
            assert_eq!(read.as_deref(), Ok("a\n\t\r\0\\\"A😀é"));
        }
    }

    #[test]
    fn test_decode_leaves_a_text_without_escapes_alone() {
        assert_eq!(
            decode("plain → text", Quote::Double).as_deref(),
            Ok("plain → text")
        );
        assert_eq!(decode("", Quote::Double).as_deref(), Ok(""));
    }

    #[test]
    fn test_decode_escapes_a_single_quote_only_between_single_quotes() {
        assert_eq!(decode(r"\'", Quote::Single).as_deref(), Ok("'"));
        assert_eq!(
            refused(r"\'", Quote::Double),
            (r"\'", Reason::UnknownEscape)
        );
    }

    #[test]
    fn test_decode_places_the_first_bad_escape() {
        assert_eq!(
            refused(r"é\n\q\w", Quote::Double),
            (r"\q", Reason::UnknownEscape)
        );
        assert_eq!(
            refused(r"\é", Quote::Double),
            (r"\é", Reason::UnknownEscape)
        );
    }

    #[test]
    fn test_decode_a_malformed_code_stops_at_the_end_of_the_word() {
        let malformed = [
            (r"\u{zz} b", r"\u{zz}"),
            (r"\u{} b", r"\u{}"),
            (r"\u{D800}", r"\u{D800}"),
            (r"\u{110000}", r"\u{110000}"),
            (r"\u{-1}", r"\u{-1}"),
            (r"\u41}", r"\u41}"),
            (r"\u{41 and }", r"\u"),
            (r"\u{41", r"\u"),
            (r"\u", r"\u"),
        ];
        for (body, escape) in malformed {
            let expected = (escape, Reason::MalformedUnicodeEscape);
            assert_eq!(refused(body, Quote::Double), expected, "{body}");
        }
    }

    #[test]
    fn test_escape_string_body_leaves_a_single_quote_alone() {
        assert_eq!(escape_string_body("it's"), "it's");
        assert_eq!(escape_string_body("\""), "\\\"");
    }
}
