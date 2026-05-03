//! Parse `for`, `while`, `do-while`, and `for-of` / `for-in` loops.

use crate::error::ParseError;
use crate::messages::{
    ERR_EXPECTED_FOR_PATTERN, ERR_EXPECTED_OF_OR_IN, ERR_FOR_PATTERN_EXPECTED_CLOSE,
};
use crate::parser::Parser;
use axle_ast::{ForPattern, Span, Statement, StatementKind, VectorizeHint};
use axle_lexer::Token;

impl Parser {
    /// Parse for or foreach loop, optionally carrying a `@vectorize`
    /// hint to attach onto whichever shape the body resolves to.
    /// Tries three variants: simple for-of/in (no parens), typed for-of/in (parens + type), classic for loop
    pub(super) fn parse_for_or_foreach(
        &mut self,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::For)?;

        // Try: for pattern of/in expression { body }  (no parens)
        if self.check_identifier() || self.check(&Token::LBracket) {
            if let Ok(stmt) = self
                .with_speculation(|p| p.try_parse_for_of_or_in_simple(start, vectorize_hint))
            {
                return Ok(stmt);
            }
        }

        // Try: for (type pattern of/in expr) or for (pattern of/in expr) or classic for.
        // Parentheses are optional for the classic form: `for i = 0; i < 10; i = i + 1 {`.
        // Without parens, only the classic form is reachable.
        let has_paren = self.match_token(&Token::LParen);

        if has_paren {
            // Try pattern without type first (e.g., for ([x, y] of pairs) or for (n of nums))
            if self.check(&Token::LBracket) || self.check(&Token::LParen) || self.check_identifier()
            {
                if let Ok(stmt) = self.with_speculation(|p| {
                    p.try_parse_for_of_or_in_untyped(start, vectorize_hint)
                }) {
                    return Ok(stmt);
                }
            }

            // Try type + pattern (e.g., for (i64 x of nums))
            if self.is_variable_decl_start() {
                if let Ok(stmt) = self.with_speculation(|p| {
                    p.try_parse_for_of_or_in_typed(start, vectorize_hint)
                }) {
                    return Ok(stmt);
                }
            }
        }

        // Classic for loop: init; cond; update (paren already consumed if present)
        self.parse_for_classic(start, has_paren, vectorize_hint)
    }

    /// Parse: for pattern of/in expression { body }
    /// Called only when we've already determined pattern is next
    pub(super) fn try_parse_for_of_or_in_simple(
        &mut self,
        start: Span,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        let pattern = self.try_parse_for_pattern()?;
        self.finish_for_of_or_in(start, pattern, false, vectorize_hint)
    }

    /// Parse: for (pattern of/in expression) { body }
    /// No type annotation, just pattern directly
    /// Assumes opening paren already consumed
    pub(super) fn try_parse_for_of_or_in_untyped(
        &mut self,
        start: Span,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        let pattern = self.try_parse_for_pattern()?;
        self.finish_for_of_or_in(start, pattern, true, vectorize_hint)
    }

    /// Parse: for (type pattern of/in expression) { body }
    /// Assumes opening paren already consumed
    pub(super) fn try_parse_for_of_or_in_typed(
        &mut self,
        start: Span,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        self.parse_type()?; // Parse and discard type (used for lookahead only)
        let pattern = self.try_parse_for_pattern()?;
        self.finish_for_of_or_in(start, pattern, true, vectorize_hint)
    }

    /// Shared finisher for for-of/in parsing after pattern is available.
    /// Handles: of/in keyword check, iterable expression, optional RParen, body block.
    /// `consume_rparen`: if true, expect and consume `)` after the iterable.
    pub(super) fn finish_for_of_or_in(
        &mut self,
        start: Span,
        pattern: ForPattern,
        consume_rparen: bool,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        if !self.check(&Token::Of) && !self.check(&Token::In) {
            return Err(self.error(ERR_EXPECTED_OF_OR_IN));
        }
        let is_of = self.match_token(&Token::Of);
        if !is_of {
            self.expect(Token::In)?;
        }
        let iterable = self.parse_expression()?;
        if consume_rparen {
            self.expect(Token::RParen)?;
        }
        let body = self.parse_block()?;

        let kind = if is_of {
            StatementKind::ForOf {
                pattern,
                iterable,
                body,
                vectorize_hint,
            }
        } else {
            StatementKind::ForIn {
                pattern,
                iterable,
                body,
                vectorize_hint,
            }
        };
        Ok(self.make_stmt(kind, start.merge(self.previous_span())))
    }

    /// Parse classic C-style for loop: for (init; cond; update) { body }
    /// `has_paren` indicates whether an opening `(` was already consumed.
    pub(super) fn parse_for_classic(
        &mut self,
        start: Span,
        has_paren: bool,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        let init = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(Box::new(self.parse_for_init()?))
        };
        self.expect(Token::Semicolon)?;

        let condition = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect(Token::Semicolon)?;

        // Update slot is empty when the next token closes the for-header:
        // `)` if parens are in use, `{` otherwise (the body brace).
        let header_closer = if has_paren {
            Token::RParen
        } else {
            Token::LBrace
        };
        let update = if self.check(&header_closer) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        if has_paren {
            self.expect(Token::RParen)?;
        }
        let body = self.parse_block()?;

        Ok(self.make_stmt(
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
                vectorize_hint,
            },
            start,
        ))
    }

    /// Try to parse a for pattern (identifier or destructured list).
    pub(super) fn try_parse_for_pattern(&mut self) -> Result<ForPattern, ParseError> {
        if self.check(&Token::LBracket) {
            // Destructuring with brackets: [x, y, z]
            let names = self.parse_identifier_list_delimited(Token::LBracket, Token::RBracket)?;
            Ok(ForPattern::Destructure(names))
        } else if self.check(&Token::LParen) {
            // Destructuring with parens: (x, y, z)
            let names = self.parse_identifier_list_delimited(Token::LParen, Token::RParen)?;
            Ok(ForPattern::Destructure(names))
        } else if let Token::Identifier(name) = &self.peek() {
            // Simple identifier: x or item
            let name = name.clone();
            self.advance();
            Ok(ForPattern::Identifier(name))
        } else {
            Err(self.error(ERR_EXPECTED_FOR_PATTERN))
        }
    }

    /// Parse a comma-separated list of identifiers enclosed in `open`…`close` tokens.
    /// Consumes the opening delimiter before calling.
    pub(super) fn parse_identifier_list_delimited(
        &mut self,
        open: Token,
        close: Token,
    ) -> Result<Vec<String>, ParseError> {
        self.expect(open)?;
        let mut names = vec![];
        loop {
            if let Token::Identifier(name) = &self.peek() {
                names.push(name.clone());
                self.advance();
            } else {
                return Err(self.error(ERR_FOR_PATTERN_EXPECTED_CLOSE));
            }
            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        self.expect(close)?;
        Ok(names)
    }

    /// Parse for loop initialization
    /// Note: WITHOUT consuming trailing semicolon (for loop context handles it)
    pub(super) fn parse_for_init(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        if self.is_variable_decl_start() {
            let decl = self.parse_variable_decl_inner()?;
            Ok(self.make_stmt(
                StatementKind::VariableDecl(decl),
                start.merge(self.previous_span()),
            ))
        } else {
            let expr = self.parse_expression()?;
            Ok(self.make_stmt(
                StatementKind::Expression(expr),
                start.merge(self.previous_span()),
            ))
        }
    }

    /// Parse while loop
    pub(super) fn parse_while(
        &mut self,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::While)?;
        // Parentheses around condition are optional.
        let has_paren = self.match_token(&Token::LParen);
        let condition = self.parse_expression()?;
        if has_paren {
            self.expect(Token::RParen)?;
        }
        let body = self.parse_block()?;

        Ok(self.make_stmt(
            StatementKind::While {
                condition,
                body,
                vectorize_hint,
            },
            start,
        ))
    }

    /// Parse do-while loop
    pub(super) fn parse_do_while(
        &mut self,
        vectorize_hint: Option<VectorizeHint>,
    ) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Do)?;
        let body = self.parse_block()?;
        self.expect(Token::While)?;
        // Parentheses around condition are optional.
        let has_paren = self.match_token(&Token::LParen);
        let condition = self.parse_expression()?;
        if has_paren {
            self.expect(Token::RParen)?;
        }
        self.expect(Token::Semicolon)?;

        Ok(self.make_stmt(
            StatementKind::DoWhile {
                body,
                condition,
                vectorize_hint,
            },
            start,
        ))
    }
}
