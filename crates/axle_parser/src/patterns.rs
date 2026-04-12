//! Pattern parsing for match expressions and statements.
//!
//! Patterns are used in `match` statements/expressions to destructure values
//! and bind variables. This module provides:
//! - `parse_pattern()` — Parse a single pattern (binding, variant, literal, wildcard)
//! - `parse_match_arms()` — Parse a match body (after `{` has been consumed)

use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_MATCH_ARM_SEPARATOR, ERR_EXPECTED_PATTERN};
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{ExpressionKind, MatchArm, Pattern};

impl Parser {
    /// Parse pattern (for match)
    pub(crate) fn parse_pattern(&mut self) -> Result<Pattern, ParseError> {
        let start = self.current_span();
        match self.peek() {
            Token::Identifier(_) => {
                let mut name = self.expect_identifier()?;

                // Handle scoped paths: Color::Red
                if self.match_token(&Token::ColonColon) {
                    let variant_name = self.expect_identifier()?;
                    name = format!("{}::{}", name, variant_name);
                }

                // Could be a binding or a variant
                if self.check(&Token::LParen) {
                    // Variant pattern: Some(x)
                    self.advance();
                    let mut bindings = vec![];
                    if !self.check(&Token::RParen) {
                        loop {
                            bindings.push(self.expect_identifier()?);
                            if !self.match_token(&Token::Comma) {
                                break;
                            }
                        }
                    }
                    self.expect(Token::RParen)?;
                    Ok(Pattern::Variant { name, bindings })
                } else {
                    // Binding pattern: x
                    Ok(Pattern::Binding(name))
                }
            }
            Token::IntLiteral(v) => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::IntLiteral(v), start);
                Ok(Pattern::Literal(expr))
            }
            Token::StringLiteral(s) => {
                let s = s.clone();
                self.advance();
                let expr = self.make_expr(ExpressionKind::StringLiteral(s), start);
                Ok(Pattern::Literal(expr))
            }
            Token::True => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::BoolLiteral(true), start);
                Ok(Pattern::Literal(expr))
            }
            Token::False => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::BoolLiteral(false), start);
                Ok(Pattern::Literal(expr))
            }
            Token::Null => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::NullLiteral, start);
                Ok(Pattern::Literal(expr))
            }
            Token::Tilde => {
                self.advance();
                Ok(Pattern::Wildcard)
            }
            _ => Err(self.error(&format!("{}, got {:?}", ERR_EXPECTED_PATTERN, self.peek()))),
        }
    }

    /// Parse the interior of a `match` body (after `{` has been consumed).
    ///
    /// `require_separator` controls whether a `,` or `;` between arms is mandatory
    /// (match statement) or merely optional (match expression).
    pub(crate) fn parse_match_arms(
        &mut self,
        require_separator: bool,
    ) -> Result<Vec<MatchArm>, ParseError> {
        let mut arms = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let arm_start = self.current_span();
            let pattern = self.parse_pattern()?;
            self.expect(Token::FatArrow)?;
            let body = self.parse_expression()?;

            if !self.check(&Token::RBrace) {
                let has_sep =
                    self.match_token(&Token::Comma) || self.match_token(&Token::Semicolon);
                if require_separator && !has_sep {
                    return Err(self.error(ERR_EXPECTED_MATCH_ARM_SEPARATOR));
                }
            }

            arms.push(MatchArm {
                pattern,
                body,
                span: arm_start,
            });
        }

        Ok(arms)
    }
}
