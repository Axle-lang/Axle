//! The text of a string: what it says as written, and the `${…}` holes in it.
//!
//! The holes are found here, where a `$` written with a backslash can still be
//! told from one written bare. What a hole holds is code, and stays the text
//! that was written: the parser reads it as it reads the rest of the file.

use std::ops::Range;

use crate::lexer::span_offset;
use crate::literals::escape::{Escape, Quote, BACKSLASH};
use crate::literals::quoted::QUOTE_LEN;
use crate::refusal::{Reason, Refusal};

/// What opens a hole, and what closes it.
pub(super) const HOLE_OPEN: &str = "${";
const HOLE_CLOSE: char = '}';

/// What a string literal holds, in the order it is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    /// Two plain parts never stand side by side, and none is empty.
    parts: Box<[TextPart]>,
}

/// One part of a string.
#[derive(Debug, Clone, PartialEq)]
pub enum TextPart {
    /// Text to show as it is, its escapes read.
    Plain(Box<str>),
    /// A `${…}`.
    Hole(Hole),
}

/// The code of a `${…}`.
#[derive(Debug, Clone, PartialEq)]
pub struct Hole {
    /// What is written between the braces, less the backslashes that kept a
    /// quote from closing the string around it.
    pub code: Box<str>,
    /// Where it is written, in bytes from the opening quote of the string.
    pub written: Range<u32>,
}

impl Text {
    /// The parts, in order; none for an empty string.
    pub fn parts(&self) -> &[TextPart] {
        &self.parts
    }

    /// The whole text, when it has no hole.
    pub fn plain(&self) -> Option<&str> {
        match self.parts() {
            [] => Some(""),
            [TextPart::Plain(text)] => Some(text),
            _ => None,
        }
    }
}

impl From<&str> for Text {
    /// A text that says `plain`, with no hole.
    fn from(plain: &str) -> Self {
        let part = (!plain.is_empty()).then(|| TextPart::Plain(plain.into()));
        Self {
            parts: part.into_iter().collect(),
        }
    }
}

/// Reads the parts of one literal.
pub(super) struct TextReader<'a> {
    /// What is written between the quotes.
    body: &'a str,
    quote: Quote,
    /// How far `body` is read.
    at: usize,
    /// The plain text read since the last hole.
    plain: String,
    parts: Vec<TextPart>,
}

impl<'a> TextReader<'a> {
    /// A reader of `body`, which is written between `quote`s.
    pub(super) fn new(body: &'a str, quote: Quote) -> Self {
        Self {
            body,
            quote,
            at: 0,
            plain: String::new(),
            parts: Vec::new(),
        }
    }

    /// Read the whole literal.
    ///
    /// # Errors
    ///
    /// The first escape that means nothing, or hole that nothing closes, placed
    /// from the start of the body.
    pub(super) fn read(mut self) -> Result<Text, Refusal> {
        while let Some(plain) = self.rest().find([BACKSLASH, '$']) {
            self.take_plain(plain);
            if self.rest().starts_with(BACKSLASH) {
                self.read_escape()?;
            } else if self.rest().starts_with(HOLE_OPEN) {
                self.read_hole()?;
            } else {
                self.take_plain('$'.len_utf8());
            }
        }
        self.take_plain(self.rest().len());
        self.end_plain();
        Ok(Text {
            parts: self.parts.into(),
        })
    }

    fn rest(&self) -> &'a str {
        &self.body[self.at..]
    }

    /// Take the next `len` bytes as they are.
    fn take_plain(&mut self, len: usize) {
        self.plain.push_str(&self.rest()[..len]);
        self.at += len;
    }

    /// Make a part of the plain text read so far, if there is any.
    fn end_plain(&mut self) {
        if !self.plain.is_empty() {
            self.parts.push(TextPart::Plain(self.plain.as_str().into()));
            self.plain.clear();
        }
    }

    fn read_escape(&mut self) -> Result<(), Refusal> {
        let escape =
            Escape::read(self.rest(), self.quote).map_err(|refusal| refusal.moved_by(self.at))?;
        self.plain.push(escape.character);
        self.at += escape.len;
        Ok(())
    }

    fn read_hole(&mut self) -> Result<(), Refusal> {
        self.end_plain();
        let start = self.at + HOLE_OPEN.len();
        let Some(HoleCode { code, len }) = HoleCode::read(&self.body[start..], self.quote) else {
            return Err(Refusal::at(Reason::UnclosedHole, self.at..start));
        };
        let end = start + len;
        self.parts.push(TextPart::Hole(Hole {
            code: code.into(),
            written: span_offset(QUOTE_LEN + start)..span_offset(QUOTE_LEN + end),
        }));
        self.at = end + HOLE_CLOSE.len_utf8();
        Ok(())
    }
}

/// The code of one hole, read out of the string around it.
struct HoleCode {
    code: String,
    /// How many bytes it is written with.
    len: usize,
}

impl HoleCode {
    /// The code `written` starts with, up to the `}` that closes its hole; `None`
    /// when none does.
    ///
    /// A backslash belongs to the code, which is read later by the same rules as
    /// any other. Only one before the quote of the string around the hole is the
    /// string's: without it, that quote would have closed the string.
    fn read(written: &str, around: Quote) -> Option<Self> {
        let mut code = String::new();
        let mut nesting = Nesting::default();
        let mut characters = written.char_indices();
        while let Some((at, mut character)) = characters.next() {
            if character == BACKSLASH {
                let (_, escaped) = characters.next()?;
                if escaped != around.character() {
                    code.extend([BACKSLASH, escaped]);
                    continue;
                }
                character = escaped;
            }
            if nesting.is_closed_by(character) {
                return Some(Self { code, len: at });
            }
            code.push(character);
        }
        None
    }
}

/// What is open at a point of a hole's code.
#[derive(Default)]
struct Nesting {
    /// The quote of the literal being read, if any: a brace in it is text.
    literal: Option<char>,
    /// How many braces the code opened itself.
    braces: usize,
}

impl Nesting {
    /// Take one more character in, and answer whether it is the `}` of the hole.
    fn is_closed_by(&mut self, character: char) -> bool {
        match (self.literal, character) {
            (Some(quote), _) if character == quote => self.literal = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => self.literal = Some(character),
            (None, '{') => self.braces += 1,
            (None, HOLE_CLOSE) => match self.braces.checked_sub(1) {
                Some(still_open) => self.braces = still_open,
                None => return true,
            },
            (None, _) => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(body: &str, quote: Quote) -> Text {
        TextReader::new(body, quote)
            .read()
            .expect("a well-formed text")
    }

    /// The parts of `body`, a hole shown as its code between `<` and `>`.
    fn shown(body: &str, quote: Quote) -> Vec<String> {
        let show = |part: &TextPart| match part {
            TextPart::Plain(text) => text.to_string(),
            TextPart::Hole(hole) => format!("<{}>", hole.code),
        };
        read(body, quote).parts().iter().map(show).collect()
    }

    #[test]
    fn test_read_splits_the_text_at_its_holes() {
        let cases: [(&str, &[&str]); 7] = [
            ("", &[]),
            ("plain", &["plain"]),
            ("${x}", &["<x>"]),
            ("a${x}b${y}", &["a", "<x>", "b", "<y>"]),
            ("${x}${y}", &["<x>", "<y>"]),
            ("$${x}$", &["$", "<x>", "$"]),
            ("5$ {x} $x", &["5$ {x} $x"]),
        ];
        for (body, parts) in cases {
            assert_eq!(shown(body, Quote::Double), parts, "{body}");
        }
    }

    #[test]
    fn test_read_a_dollar_that_is_escaped_opens_nothing() {
        for body in [r"\${x}", r"\u{24}{x}", r"$\u{7b}x}"] {
            assert_eq!(read(body, Quote::Double).plain(), Some("${x}"), "{body}");
        }
    }

    #[test]
    fn test_read_a_hole_ends_at_the_brace_that_closes_it() {
        let holes = [
            ("${ {a} }", "< {a} >"),
            (r#"${ f("}") }"#, r#"< f("}") >"#),
            ("${ '}' }", "< '}' >"),
            ("${ '{' }", "< '{' >"),
            (r#"${ "\"}" }"#, r#"< "\"}" >"#),
        ];
        for (body, hole) in holes {
            assert_eq!(shown(body, Quote::Backtick), [hole], "{body}");
        }
    }

    #[test]
    fn test_read_a_hole_keeps_its_own_backslashes() {
        let holes = [
            (r#"${f("\d\n")}"#, Quote::Backtick, r#"<f("\d\n")>"#),
            (r#"${f(\"\d\n\")}"#, Quote::Double, r#"<f("\d\n")>"#),
            (r"${f(\`a\`)}", Quote::Backtick, "<f(`a`)>"),
        ];
        for (body, quote, hole) in holes {
            assert_eq!(shown(body, quote), [hole], "{body}");
        }
    }

    #[test]
    fn test_read_places_a_hole_from_the_opening_quote() {
        let literal = r#""é\t${x} \u{41}${yy}""#;
        let body = &literal[QUOTE_LEN..literal.len() - QUOTE_LEN];
        let text = read(body, Quote::Double);
        for part in text.parts() {
            if let TextPart::Hole(hole) = part {
                let written = hole.written.start as usize..hole.written.end as usize;
                assert_eq!(&literal[written], &*hole.code);
            }
        }
    }

    #[test]
    fn test_read_a_hole_nothing_closes_is_refused_on_its_opener() {
        for body in ["ab${x", "ab${", "ab${ {x}", "ab${ '}'", r"ab${x\\"] {
            assert_eq!(
                TextReader::new(body, Quote::Double).read(),
                Err(Refusal::at(Reason::UnclosedHole, 2..4)),
                "{body}"
            );
        }
    }

    #[test]
    fn test_plain_answers_only_for_a_text_without_a_hole() {
        assert_eq!(read("", Quote::Double).plain(), Some(""));
        assert_eq!(read(r"a\tb", Quote::Double).plain(), Some("a\tb"));
        assert_eq!(read("${x}", Quote::Double).plain(), None);
        assert_eq!(Text::from("a").plain(), Some("a"));
        assert_eq!(Text::from(""), read("", Quote::Double));
    }
}
