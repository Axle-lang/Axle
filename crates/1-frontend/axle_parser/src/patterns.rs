//! Pattern parsing for match expressions and statements.
//!
//! Patterns are used in `match` statements/expressions to destructure values
//! and bind variables. This module provides:
//! - `parse_pattern()` — Parse a single pattern (binding, variant, literal, wildcard)
//! - `parse_match_arms()` — Parse a match body (after `{` has been consumed)

use axle_ast::expression::ExpressionKind;
use axle_ast::pattern::Pattern;
use axle_ast::statement::MatchArm;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::{self, ERR_EXPECTED_MATCH_ARM_SEPARATOR};
use crate::parser::{Nesting, Parser};

impl Parser {
    /// Parse a single base pattern (without Or).
    fn parse_base_pattern(&mut self) -> Result<Pattern, ParseError> {
        let start = self.current_span();
        match self.peek() {
            Token::Identifier(_) => {
                let mut name = self.expect_identifier()?;

                // Handle scoped paths: Color::Red
                let scoped = self.match_token(&Token::ColonColon);
                if scoped {
                    let variant_name = self.expect_identifier()?;
                    name = format!("{}::{}", name, variant_name);
                }

                // Could be a binding, a variant, a struct
                // destructuring pattern, or a range pattern with a
                // named lower bound.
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
                } else if self.check(&Token::LBrace) {
                    // Struct pattern: Point { x: 0, y: _ }
                    self.advance();
                    let mut fields = vec![];
                    while !self.check(&Token::RBrace) {
                        let field_name = self.expect_identifier()?;
                        self.expect(Token::Colon)?;
                        let sub_pat = self.parse_pattern()?;
                        fields.push((field_name, sub_pat));
                        if !self.match_token(&Token::Comma) {
                            break;
                        }
                    }
                    self.expect(Token::RBrace)?;
                    Ok(Pattern::Struct { name, fields })
                } else if self.check(&Token::DotDot) || self.check(&Token::DotDotEq) {
                    let inclusive = self.match_token(&Token::DotDotEq);
                    if !inclusive {
                        self.expect(Token::DotDot)?;
                    }
                    let start_expr = self.make_expr(ExpressionKind::Identifier(name), start);
                    let end_expr = self.parse_range_pattern_bound()?;
                    Ok(Pattern::Range {
                        start: start_expr,
                        end: end_expr,
                        inclusive,
                    })
                } else if scoped {
                    // Qualified `Enum::Variant` with no payload — a nullary
                    // variant pattern, not a binding (a binding is a single
                    // bare identifier).
                    Ok(Pattern::Variant {
                        name,
                        bindings: vec![],
                    })
                } else {
                    // Binding pattern: x
                    Ok(Pattern::Binding(name))
                }
            }
            &Token::IntLiteral(v) => {
                self.advance();
                let start_expr = self.make_expr(ExpressionKind::IntLiteral(v.into()), start);
                // Check for range pattern: 1..10, 1..=10, or 1..MAX,
                // 1..=MAX. The end bound now accepts identifiers as
                // well as int literals — sema resolves the name and
                // codegen reads the local/param at the match site.
                if self.check(&Token::DotDot) || self.check(&Token::DotDotEq) {
                    let inclusive = self.match_token(&Token::DotDotEq);
                    if !inclusive {
                        self.expect(Token::DotDot)?;
                    }
                    let end_expr = self.parse_range_pattern_bound()?;
                    return Ok(Pattern::Range {
                        start: start_expr,
                        end: end_expr,
                        inclusive,
                    });
                }
                Ok(Pattern::Literal(start_expr))
            }
            Token::StringLiteral(_) => {
                let text = self
                    .match_fixed_text()
                    .ok_or_else(|| self.error(messages::ERR_INTERPOLATION_IN_PATTERN))?;
                let expr = self.make_expr(ExpressionKind::StringLiteral(text), start);
                Ok(Pattern::Literal(expr))
            }
            &Token::CharLiteral(c) => {
                self.advance();
                let start_expr = self.make_expr(ExpressionKind::CharLiteral(c), start);
                // `'a'..'z'` / `'a'..='z'` — the same range shape the
                // integer arm above accepts, because `char` is an
                // ordered scalar and the bound grammar is shared.
                if self.check(&Token::DotDot) || self.check(&Token::DotDotEq) {
                    let inclusive = self.match_token(&Token::DotDotEq);
                    if !inclusive {
                        self.expect(Token::DotDot)?;
                    }
                    let end_expr = self.parse_range_pattern_bound()?;
                    return Ok(Pattern::Range {
                        start: start_expr,
                        end: end_expr,
                        inclusive,
                    });
                }
                Ok(Pattern::Literal(start_expr))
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
            _ => Err(self.error(&messages::expected_pattern(self.peek()))),
        }
    }

    /// Parse a range-pattern bound expression — accepts an integer or
    /// character literal (the integer form with optional unary `-`) or
    /// a bare identifier. The identifier resolves at sema time to
    /// whatever scalar binding the match scope can see (local, param,
    /// named constant via `Identifier`). Wrapping `parse_expression`
    /// would gobble downstream `|` and `=>` tokens, hence the narrow
    /// grammar.
    ///
    /// The bound's own kind is not matched against the range's lower
    /// bound here: sema owns that, and rejects a mixed range with the
    /// diagnostic that names both types.
    fn parse_range_pattern_bound(
        &mut self,
    ) -> Result<axle_ast::expression::Expression, ParseError> {
        let start = self.current_span();
        match self.peek() {
            &Token::IntLiteral(v) => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::IntLiteral(v.into()), start))
            }
            &Token::CharLiteral(c) => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::CharLiteral(c), start))
            }
            Token::Minus => {
                self.advance();
                if let &Token::IntLiteral(v) = self.peek() {
                    self.advance();
                    Ok(self.make_expr(ExpressionKind::IntLiteral(-i128::from(v)), start))
                } else {
                    Err(self.error("expected integer literal after `-` in range pattern"))
                }
            }
            Token::Identifier(name) => {
                let name = name.clone();
                self.advance();
                Ok(self.make_expr(ExpressionKind::Identifier(name), start))
            }
            _ => Err(self.error(
                "expected integer literal, character literal or identifier as range pattern bound",
            )),
        }
    }

    /// Parse pattern (for match) — supports Or-patterns: Pat1 | Pat2
    ///
    /// A struct pattern holds a pattern per field (`P { a: P { a: … } }`), so this
    /// entry re-enters itself without passing through an expression entry; it is
    /// bounded like one.
    pub(crate) fn parse_pattern(&mut self) -> Result<Pattern, ParseError> {
        self.with_depth(Nesting::Expression, |p| p.parse_pattern_inner())
    }

    fn parse_pattern_inner(&mut self) -> Result<Pattern, ParseError> {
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
            // bool expression that runs after the pattern matches
            // and before the body — if it returns false, the match
            // falls through to the next arm.
            let guard = if self.match_token(&Token::If) {
                Some(self.parse_expression()?)
            } else {
                None
            };
            self.expect_arm_arrow()?;
            // Match arm body: either a block `{ ... }` or a single expression.
            // Block bodies don't need a trailing comma/semicolon separator.
            let body_is_block = self.check(&Token::LBrace);
            let body = if body_is_block {
                let block_start = self.current_span();
                let block = self.parse_block()?;
                let span = block_start.merge(self.previous_span());
                self.make_expr(ExpressionKind::Block(block), span)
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
