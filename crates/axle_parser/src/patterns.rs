//! Pattern parsing for match expressions and statements.
//!
//! Patterns are used in `match` statements/expressions to destructure values
//! and bind variables. This module provides:
//! - `parse_pattern()` — Parse a single pattern (binding, variant, literal, wildcard)
//! - `parse_match_arms()` — Parse a match body (after `{` has been consumed)

use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_MATCH_ARM_SEPARATOR, ERR_EXPECTED_PATTERN};
use crate::parser::Parser;
use axle_ast::{ExpressionKind, MatchArm, Pattern};
use axle_lexer::Token;

impl Parser {
    /// Parse a single base pattern (without Or).
    fn parse_base_pattern(&mut self) -> Result<Pattern, ParseError> {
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
                let start_expr = self.make_expr(ExpressionKind::IntLiteral(v), start);
                // Check for range pattern: 1..10 or 1..=10
                if self.check(&Token::DotDot) || self.check(&Token::DotDotEq) {
                    let inclusive = self.match_token(&Token::DotDotEq);
                    if !inclusive {
                        self.expect(Token::DotDot)?;
                    }
                    let end_start = self.current_span();
                    if let Token::IntLiteral(end_v) = self.peek().clone() {
                        self.advance();
                        let end_expr = self.make_expr(ExpressionKind::IntLiteral(end_v), end_start);
                        return Ok(Pattern::Range {
                            start: start_expr,
                            end: end_expr,
                            inclusive,
                        });
                    }
                }
                Ok(Pattern::Literal(start_expr))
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

    /// Parse pattern (for match) — supports Or-patterns: Pat1 | Pat2
    pub(crate) fn parse_pattern(&mut self) -> Result<Pattern, ParseError> {
        let first = self.parse_base_pattern()?;

        // Check for Or-pattern: Pat1 | Pat2 | ...
        if self.check(&Token::Pipe) {
            let mut alternatives = vec![first];
            while self.match_token(&Token::Pipe) {
                alternatives.push(self.parse_base_pattern()?);
            }
            Ok(Pattern::Or(alternatives))
        } else {
            Ok(first)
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
            // Optional guard: `pat if cond => body`. The guard is a
            // boolean expression that runs after the pattern matches
            // and before the body — if it returns false, the match
            // falls through to the next arm.
            let guard = if self.match_token(&Token::If) {
                Some(self.parse_expression()?)
            } else {
                None
            };
            self.expect(Token::FatArrow)?;
            // Match arm body: either a block `{ ... }` or a single expression.
            // Block bodies don't need a trailing comma/semicolon separator.
            let body_is_block = self.check(&Token::LBrace);
            let body = if body_is_block {
                let block_start = self.current_span();
                let block = self.parse_block()?;
                let span = block_start.merge(self.previous_span());
                self.make_expr(axle_ast::ExpressionKind::Block(block), span)
            } else {
                self.parse_expression()?
            };

            if !self.check(&Token::RBrace) {
                // Block bodies act as their own separator (the closing `}` is sufficient)
                if !body_is_block {
                    let has_sep =
                        self.match_token(&Token::Comma) || self.match_token(&Token::Semicolon);
                    if require_separator && !has_sep {
                        return Err(self.error(ERR_EXPECTED_MATCH_ARM_SEPARATOR));
                    }
                } else {
                    // Optional separator after block body
                    self.match_token(&Token::Comma);
                    self.match_token(&Token::Semicolon);
                }
            }

            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span: arm_start,
            });
        }

        Ok(arms)
    }
}
