//! Escapes: the table that reads them, and the one that writes them.
//!
//! The two are inverses: whatever [`escape_body`] writes, the lexer reads back as
//! the text it was given. A printer re-quoting a literal and the lexer share this file so that they
//! cannot disagree.

use crate::refusal::{Reason, Refusal};

/// What starts an escape.
pub(super) const BACKSLASH: char = '\\';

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
    /// The quote itself.
    pub const fn character(self) -> char {
        match self {
            Self::Double => '"',
            Self::Backtick => '`',
            Self::Single => '\'',
        }
    }

    /// The character a backslash and `letter` stand for between these quotes.
    /// The two quotes a string may take escape alike, so that a string can change
    /// quotes and keep its text.
    fn escaped(self, letter: char) -> Option<char> {
        match (self, letter) {
            (_, 'n') => Some('\n'),
            (_, 't') => Some('\t'),
            (_, 'r') => Some('\r'),
            (_, '0') => Some('\0'),
            (_, BACKSLASH | '"') => Some(letter),
            (Self::Double | Self::Backtick, '`' | '$') => Some(letter),
            (Self::Single, '\'') => Some(letter),
            _ => None,
        }
    }
}

/// One escape, read.
pub(super) struct Escape {
    pub(super) character: char,
    /// How many bytes it is written with, the backslash included.
    pub(super) len: usize,
}

impl Escape {
    /// The escape `written` starts with.
    ///
    /// # Errors
    ///
    /// An escape that means nothing, placed from the start of `written`.
    pub(super) fn read(written: &str, quote: Quote) -> Result<Self, Refusal> {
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

/// Write `body` so that, between `quote`s, it reads back as `body`. A character
/// that needs no escape is left as it is.
pub fn escape_body(body: &str, quote: Quote) -> String {
    let mut out = String::with_capacity(body.len());
    let mut characters = body.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            BACKSLASH => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '$' if quote != Quote::Single && characters.peek() == Some(&'{') => {
                out.push_str("\\$");
            }
            _ if character == quote.character() => out.extend([BACKSLASH, character]),
            _ => out.push(character),
        }
    }
    out
}

/// [`escape_body`] for the inside of a double-quoted string literal.
pub fn escape_string_body(body: &str) -> String {
    escape_body(body, Quote::Double)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUOTES: [Quote; 3] = [Quote::Double, Quote::Backtick, Quote::Single];

    /// What `written` stands for, or why it stands for nothing. Either way, on the
    /// bytes it takes.
    fn read(written: &str, quote: Quote) -> (Result<char, Reason>, &str) {
        match Escape::read(written, quote) {
            Ok(escape) => (Ok(escape.character), &written[..escape.len]),
            Err(refusal) => {
                let at = refusal.at.expect("an escape is placed");
                (Err(refusal.reason), &written[at])
            }
        }
    }

    #[test]
    fn test_read_an_escape_every_literal_shares() {
        let shared = [
            (r"\n", '\n'),
            (r"\t", '\t'),
            (r"\r", '\r'),
            (r"\0", '\0'),
            (r"\\", '\\'),
            (r#"\""#, '"'),
            (r"\u{41}", 'A'),
            (r"\u{0041}", 'A'),
            (r"\u{1F600}", '😀'),
        ];
        for (escape, character) in shared {
            for quote in QUOTES {
                let written = format!("{escape} and more");
                assert_eq!(read(&written, quote), (Ok(character), escape));
            }
        }
    }

    #[test]
    fn test_read_an_escape_that_depends_on_the_quotes() {
        for (escape, character) in [(r"\`", '`'), (r"\$", '$')] {
            assert_eq!(read(escape, Quote::Double).0, Ok(character));
            assert_eq!(read(escape, Quote::Backtick).0, Ok(character));
            assert_eq!(read(escape, Quote::Single).0, Err(Reason::UnknownEscape));
        }
        assert_eq!(read(r"\'", Quote::Single).0, Ok('\''));
        assert_eq!(read(r"\'", Quote::Double).0, Err(Reason::UnknownEscape));
    }

    #[test]
    fn test_read_an_unknown_escape_is_one_character_long() {
        for (written, escape) in [(r"\q\w", r"\q"), (r"\éa", r"\é"), ("\\\n", "\\\n")] {
            let refused = (Err(Reason::UnknownEscape), escape);
            assert_eq!(read(written, Quote::Double), refused, "{written}");
        }
    }

    #[test]
    fn test_read_a_malformed_code_stops_at_the_end_of_the_word() {
        let malformed = [
            (r"\u{zz} b", r"\u{zz}"),
            (r"\u{} b", r"\u{}"),
            (r"\u{+41}", r"\u{+41}"),
            (r"\u{D800}", r"\u{D800}"),
            (r"\u{110000}", r"\u{110000}"),
            (r"\u41}", r"\u41}"),
            (r"\u{41 and }", r"\u"),
            (r"\u{41", r"\u"),
            (r"\u", r"\u"),
        ];
        for (written, escape) in malformed {
            let refused = (Err(Reason::MalformedUnicodeEscape), escape);
            assert_eq!(read(written, Quote::Double), refused, "{written}");
        }
    }

    #[test]
    fn test_escape_body_leaves_what_needs_no_escape() {
        assert_eq!(escape_string_body("it's 5$, `x`"), "it's 5$, `x`");
        assert_eq!(escape_body("\"$", Quote::Single), "\"$");
    }

    #[test]
    fn test_escape_body_keeps_a_dollar_from_opening_a_hole() {
        assert_eq!(escape_string_body("${x} $ {"), r"\${x} $ {");
    }
}
