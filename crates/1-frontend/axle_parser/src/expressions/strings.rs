//! String literals and `"Hello ${name}!"` interpolation.
//!
//! The lexer finds the holes of a string and hands their code over as text. That
//! code is a second program written inside a token: it is read by a second lexer
//! and a second parser, which both start counting from zero.
//!
//! Entry/exit: the hole's tokens are moved into the enclosing file's coordinates
//! before a parser ever sees them, and the sub-parser mints its ids from this
//! parser's counter. What comes back therefore means, in both namespaces, what
//! every consumer of a span or an id reads it to mean.

use axle_ast::expression::{Expression, ExpressionKind, StringPart};
use axle_ast::Span;
use axle_lexer::{tokenize, Hole, Text, TextPart};

use crate::error::{lex_errors_to_parse_error, ParseError};
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// The expression a string literal written at `literal` stands for.
    pub(super) fn parse_string(
        &mut self,
        text: &Text,
        literal: Span,
    ) -> Result<Expression, ParseError> {
        if let Some(plain) = text.plain() {
            let kind = ExpressionKind::StringLiteral(plain.to_string());
            return Ok(self.make_expr(kind, literal));
        }
        let parts = text
            .parts()
            .iter()
            .map(|part| self.parse_string_part(part, literal))
            .collect::<Result<_, _>>()?;
        Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), literal))
    }

    fn parse_string_part(
        &mut self,
        part: &TextPart,
        literal: Span,
    ) -> Result<StringPart, ParseError> {
        match part {
            TextPart::Plain(text) => Ok(StringPart::Literal(text.to_string())),
            TextPart::Hole(hole) => {
                let expression = self.parse_hole(hole, HolePlace::of(hole, literal))?;
                Ok(StringPart::Expression(Box::new(expression)))
            }
        }
    }

    fn parse_hole(&mut self, hole: &Hole, place: HolePlace) -> Result<Expression, ParseError> {
        let mut tokens = tokenize(&hole.code)
            .map_err(|errors| place.of_error(lex_errors_to_parse_error(errors, place.hole)))?;
        for token in &mut tokens {
            token.span = place.of_span(token.span);
        }
        self.with_sub_parser(tokens, Parser::parse_whole_hole)
    }

    /// One expression that spans the whole hole. `"${a b}"` is refused at `b`:
    /// an expression parser stops where the expression ends, and whatever the
    /// hole holds after it would otherwise vanish from the program unread.
    fn parse_whole_hole(&mut self) -> Result<Expression, ParseError> {
        let expression = self.parse_expression()?;
        match self.is_at_end() {
            true => Ok(expression),
            false => Err(self.error(&messages::trailing_in_interpolation(&self.peek()))),
        }
    }
}

/// Where the code of a hole is written, for spans that count from its start.
#[derive(Clone, Copy)]
struct HolePlace {
    /// The hole, in the file.
    hole: Span,
    /// Whether a byte of the code is a byte of the file. It is not when the code
    /// was written with escaped quotes: a span of it then takes the whole hole,
    /// which is coarse and true rather than precise and wrong.
    byte_for_byte: bool,
}

impl HolePlace {
    fn of(hole: &Hole, literal: Span) -> Self {
        let from_the_file = |offset: u32| literal.start().saturating_add(offset);
        Self {
            hole: Span::with_source(
                literal.source(),
                from_the_file(hole.written.start),
                from_the_file(hole.written.end),
            ),
            byte_for_byte: hole.code.len() == hole.written.len(),
        }
    }

    /// `span`, counted from the start of the code, in the file.
    fn of_span(self, span: Span) -> Span {
        match self.byte_for_byte {
            true => Span::with_source(
                self.hole.source(),
                self.hole.start().saturating_add(span.start()),
                self.hole.start().saturating_add(span.end()),
            ),
            false => self.hole,
        }
    }

    fn of_error(self, error: ParseError) -> ParseError {
        ParseError {
            span: self.of_span(error.span),
            ..error
        }
    }
}
