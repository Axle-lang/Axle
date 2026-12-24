//! Numbers: whole ones in four radixes, and the ones with a decimal point.

use std::borrow::Cow;

use logos::Lexer;

use crate::refusal::{Reason, Refusal};
use crate::token::Token;

/// What may stand between two digits to group them.
const DIGIT_SEPARATOR: char = '_';

/// How a whole number is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radix {
    /// `42`
    Decimal,
    /// `0xFF`
    Hexadecimal,
    /// `0b1010`
    Binary,
    /// `0o755`
    Octal,
}

impl Radix {
    /// The radix a number is written in, read off its first two characters.
    pub fn of(number: &str) -> Self {
        match number.as_bytes() {
            [b'0', b'x' | b'X', ..] => Self::Hexadecimal,
            [b'0', b'b' | b'B', ..] => Self::Binary,
            [b'0', b'o' | b'O', ..] => Self::Octal,
            _ => Self::Decimal,
        }
    }

    const fn base(self) -> u32 {
        match self {
            Self::Decimal => 10,
            Self::Hexadecimal => 16,
            Self::Binary => 2,
            Self::Octal => 8,
        }
    }

    /// What announces the radix, ahead of the digits.
    const fn prefix(self) -> &'static str {
        match self {
            Self::Decimal => "",
            Self::Hexadecimal => "0x",
            Self::Binary => "0b",
            Self::Octal => "0o",
        }
    }
}

/// A whole number, in the radix its prefix names.
///
/// The bound is `u64::MAX`, the widest value any integer type holds. Which type
/// the number has, and whether it fits there, is sema's to say: the annotation
/// it is assigned to decides. A leading `-` is an operator, not a digit.
pub fn integer(lexer: &mut Lexer<Token>) -> Result<i128, Refusal> {
    let number = lexer.slice();
    let radix = Radix::of(number);
    let base = radix.base();
    number[radix.prefix().len()..]
        .chars()
        .filter(|&digit| digit != DIGIT_SEPARATOR)
        .try_fold(0_u64, |value, digit| {
            let digit = u64::from(digit.to_digit(base)?);
            value.checked_mul(u64::from(base))?.checked_add(digit)
        })
        .map(i128::from)
        .ok_or_else(|| Reason::NumberOutOfRange.into())
}

/// A number with a decimal point.
///
/// One that reads as infinity, or as zero while a digit says otherwise
/// (`1.0e-400`), is out of range rather than silently another number.
pub fn float(lexer: &mut Lexer<Token>) -> Result<f64, Refusal> {
    let number = without_separators(lexer.slice());
    match number.parse::<f64>() {
        Ok(value) if value.is_finite() && !(value == 0.0 && has_a_nonzero_digit(&number)) => {
            Ok(value)
        }
        _ => Err(Reason::NumberOutOfRange.into()),
    }
}

/// Digits with letters stuck to them. Read as a number and then a name they
/// would earn an error about whatever comes next; they are one mistake.
pub fn run_into_letters<T>(_: &mut Lexer<Token>) -> Result<T, Refusal> {
    Err(Reason::NumberRunIntoLetters.into())
}

/// The spelling of a number `run_into_letters` refused, when all it lacks is a
/// decimal point before its exponent: `1e10` is `1.0e10`.
pub fn with_a_decimal_point(refused: &str) -> Option<String> {
    let marker = refused.find(['e', 'E'])?;
    let (digits, exponent) = refused.split_at(marker);
    let all_digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    (all_digits(digits) && all_digits(&exponent[1..])).then(|| format!("{digits}.0{exponent}"))
}

/// The digits of `number`, ready for the standard parser.
fn without_separators(number: &str) -> Cow<'_, str> {
    match number.contains(DIGIT_SEPARATOR) {
        true => Cow::Owned(number.replace(DIGIT_SEPARATOR, "")),
        false => Cow::Borrowed(number),
    }
}

/// Whether the digits ahead of the exponent hold one that is not zero.
fn has_a_nonzero_digit(number: &str) -> bool {
    number
        .bytes()
        .take_while(|byte| !matches!(byte, b'e' | b'E'))
        .any(|byte| matches!(byte, b'1'..=b'9'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenize;

    #[test]
    fn test_float_underflow_to_zero_is_refused() {
        assert!(tokenize("1.0e-400").is_err());
        assert!(tokenize("0.0e5").is_ok(), "a true zero is a number");
    }

    #[test]
    fn test_integer_separators_count_for_nothing_in_any_radix() {
        let spellings = ["65_535", "0xFF_FF", "0b1111_1111_1111_1111", "0o177_777"];
        for spelling in spellings {
            let tokens = tokenize(spelling).expect("a number");
            assert_eq!(tokens[0].token, Token::IntLiteral(65_535), "{spelling}");
        }
    }

    #[test]
    fn test_with_a_decimal_point_answers_only_for_a_bare_exponent() {
        assert_eq!(with_a_decimal_point("1e10").as_deref(), Some("1.0e10"));
        for other in ["1e", "e10", "1f", "1.5e", "0xe1", "12e3x"] {
            assert_eq!(with_a_decimal_point(other), None, "{other}");
        }
    }
}
