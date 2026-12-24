//! The error of the lexer, and the words of every one of them.

use std::fmt;

use axle_diagnostics::Span;

/// One mistake in the spelling of a source.
#[derive(Debug, Clone, PartialEq)]
pub struct LexError {
    /// What is wrong, and what to write.
    pub message: String,
    /// The bytes that are wrong.
    pub span: Span,
}

impl LexError {
    /// `message`, about the bytes of `span`.
    pub fn new(message: String, span: Span) -> Self {
        Self { message, span }
    }
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.message, self.span)
    }
}

impl std::error::Error for LexError {}

/// The wording of each refusal. `refused` is always the text at fault, as
/// written.
pub(crate) mod msg {
    use crate::literals::number::{with_a_decimal_point, Radix};

    pub(crate) const UNCLOSED_TEMPLATE: &str =
        "this string is never closed: add a backtick at its end";
    pub(crate) const UNCLOSED_COMMENT: &str = "this comment is never closed: add `*/` at its end";
    pub(crate) const UNCLOSED_HOLE: &str =
        "this `${` has no closing `}` in its string: add it, or write `\\${` for the text itself";
    pub(crate) const EMPTY_CHAR: &str =
        "this `char` holds no character: an empty text is a string, `\"\"`";

    /// A character no token starts with. One that does not show on a screen is
    /// named by its code, and a letter earns the rule names follow.
    pub(crate) fn unexpected_character(refused: &str) -> String {
        match refused.chars().next() {
            Some(letter) if letter.is_alphabetic() => format!(
                "unexpected character `{refused}`: a name is written with `a` to `z`, `A` to `Z`, digits and `_`"
            ),
            Some(hidden) if is_invisible(hidden) => format!(
                "unexpected invisible character U+{:04X}: delete it",
                u32::from(hidden)
            ),
            _ => format!("unexpected character `{refused}`"),
        }
    }

    /// Whether `character` leaves nothing to see: a space of some kind, or one
    /// of those `escape_debug` spells out because a screen would not draw them.
    fn is_invisible(character: char) -> bool {
        !character.is_ascii_graphic()
            && (character.is_whitespace() || character.escape_debug().len() > 1)
    }

    pub(crate) fn number_out_of_range(refused: &str) -> String {
        format!("the number `{refused}` is out of range: no type can hold it")
    }

    pub(crate) fn number_run_into_letters(refused: &str) -> String {
        if let Some(number) = with_a_decimal_point(refused) {
            return format!("an exponent needs a decimal point before it: write `{number}`");
        }
        match Radix::of(refused) {
            Radix::Hexadecimal => format!(
                "`{refused}` is not a hexadecimal number: after `0x` come the digits `0` to `9` and `a` to `f`"
            ),
            Radix::Binary => format!(
                "`{refused}` is not a binary number: after `0b` come the digits `0` and `1`"
            ),
            Radix::Octal => format!(
                "`{refused}` is not an octal number: after `0o` come the digits `0` to `7`"
            ),
            Radix::Decimal => format!(
                "`{refused}` is neither a number nor a name: a name cannot start with a digit"
            ),
        }
    }

    /// A string or a `char` left open at the end of its line.
    pub(crate) fn unclosed_quote(refused: &str) -> String {
        match refused.starts_with('\'') {
            true => "this `char` is never closed: add a `'` after its character".to_string(),
            false => "this string is never closed: add a `\"` at its end, or write it between backticks to span several lines".to_string(),
        }
    }

    pub(crate) fn several_characters(refused: &str) -> String {
        let text = refused.trim_matches('\'');
        format!("a `char` holds exactly one character: for a string, write `\"{text}\"`")
    }

    /// A backslash that means nothing before the character it stands with.
    pub(crate) fn unknown_escape(refused: &str) -> String {
        match refused.chars().last() {
            Some('\'') => {
                format!("`{refused}` is not an escape here: write `'` without the backslash")
            }
            Some('\r' | '\n') => {
                "a `\\` cannot end a line: for a backslash, write `\\\\`".to_string()
            }
            _ => format!("`{refused}` is not an escape: for a backslash, write `\\\\`"),
        }
    }

    pub(crate) fn malformed_unicode_escape(refused: &str) -> String {
        format!(
            "`{refused}` names no Unicode character: write its code in hexadecimal, as in `\\u{{1F600}}`"
        )
    }
}
