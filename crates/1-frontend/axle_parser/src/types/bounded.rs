//! Bounded integer types — `i32<0..28>` and `i32<0..=28>`.
//!
//! Entry: the parser has just consumed a primitive type (an integer, or a float
//! that sema refuses). A `<` there opens a
//! window only when the tokens after it spell `bound ..` or `bound ..=` — the
//! lookahead is what keeps `x as u8 < limit` a comparison. Exit: the primitive
//! unchanged, or an [`AxleType::Bounded`] holding the bounds as written.
//!
//! The bounds are not parsed as expressions: the closing `>` would be read as a
//! comparison. They use the grammar a range pattern's bound uses — a literal,
//! a negative literal or a name — and whether the window is non-empty and fits
//! the base is sema's refusal, which can name both ends.

use axle_ast::types::{AxleType, TypeBound};
use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// Tokens a negative literal bound spans: the `-` and the digits.
const NEGATIVE_BOUND_TOKENS: usize = 2;

impl Parser {
    /// `base`, or the bounded type a `<lo..hi>` after it makes of it.
    pub(super) fn maybe_parse_type_bounds(
        &mut self,
        base: AxleType,
    ) -> Result<AxleType, ParseError> {
        if !self.bounds_follow() {
            return Ok(base);
        }
        self.expect(Token::Less)?;
        let lo = self.parse_type_bound()?;
        let inclusive = match self.peek() {
            Token::DotDotEq => true,
            Token::DotDot => false,
            _ => {
                return Err(self.error_hint(
                    messages::ERR_TYPE_BOUND_RANGE_EXPECTED,
                    messages::HINT_TYPE_BOUND_RANGE,
                ))
            }
        };
        self.advance();
        let hi = self.parse_type_bound()?;
        self.expect_generic_close()?;
        Ok(AxleType::Bounded {
            base: Box::new(base),
            lo: Box::new(lo),
            hi: Box::new(hi),
            inclusive,
        })
    }

    /// Whether the tokens ahead are `< bound ..` or `< bound ..=`.
    fn bounds_follow(&self) -> bool {
        if !self.check(&Token::Less) {
            return false;
        }
        let bound_width = match self.peek_ahead(1) {
            Token::IntLiteral(_) | Token::Identifier(_) => 1,
            Token::Minus if matches!(self.peek_ahead(2), Token::IntLiteral(_)) => {
                NEGATIVE_BOUND_TOKENS
            }
            _ => return false,
        };
        matches!(
            self.peek_ahead(1 + bound_width),
            Token::DotDot | Token::DotDotEq
        )
    }

    /// One bound: a literal, a negative literal or a constant's name.
    fn parse_type_bound(&mut self) -> Result<TypeBound, ParseError> {
        match self.peek() {
            &Token::IntLiteral(value) => {
                self.advance();
                Ok(TypeBound::Literal(value.into()))
            }
            Token::Minus => {
                self.advance();
                match self.peek() {
                    &Token::IntLiteral(value) => {
                        self.advance();
                        Ok(TypeBound::Literal(-i128::from(value)))
                    }
                    _ => Err(self.error(messages::ERR_TYPE_BOUND_EXPECTED)),
                }
            }
            Token::Identifier(name) => {
                let name = name.clone();
                self.advance();
                Ok(TypeBound::Constant(name))
            }
            _ => Err(self.error(messages::ERR_TYPE_BOUND_EXPECTED)),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_lexer::tokenize;

    use super::*;

    fn parse(source: &str) -> Result<AxleType, ParseError> {
        let tokens = tokenize(source).expect("Lexer failed");
        Parser::new(tokens).parse_type()
    }

    #[test]
    fn test_parse_bounded_half_open_keeps_the_written_bounds() {
        let ty = parse("i32<0..28>").expect("a half-open window parses");
        assert_eq!(
            ty,
            AxleType::Bounded {
                base: Box::new(AxleType::I32),
                lo: Box::new(TypeBound::Literal(0)),
                hi: Box::new(TypeBound::Literal(28)),
                inclusive: false,
            }
        );
    }

    #[test]
    fn test_parse_bounded_inclusive_with_a_negative_bound_and_a_constant() {
        let ty = parse("i8<-5..=LIMIT>").expect("an inclusive window parses");
        assert_eq!(
            ty,
            AxleType::Bounded {
                base: Box::new(AxleType::I8),
                lo: Box::new(TypeBound::Literal(-5)),
                hi: Box::new(TypeBound::Constant("LIMIT".to_string())),
                inclusive: true,
            }
        );
    }

    #[test]
    fn test_parse_bounded_nested_close_splits_the_fused_token() {
        let ty = parse("ptr<u8<0..9>>").expect("the fused `>>` closes both levels");
        let AxleType::Pointer(Some(inner)) = ty else {
            panic!("expected a typed pointer");
        };
        assert!(matches!(*inner, AxleType::Bounded { .. }));
    }

    #[test]
    fn test_parse_bounded_without_a_range_is_not_a_window() {
        assert_eq!(parse("i32").expect("plain primitive"), AxleType::I32);
    }

    #[test]
    fn test_parse_bounded_unterminated_window_is_an_error() {
        assert!(parse("i32<0..").is_err());
    }
}
