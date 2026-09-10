//! String literals and `"Hello ${name}!"` interpolation. The inner
//! expressions inside `${…}` are re-parsed with a fresh `Parser`, then
//! their spans are remapped to the surrounding source.

use axle_ast::{Expression, ExpressionKind, Span, StringPart};

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    pub(super) fn parse_string_or_interpolation(
        &mut self,
        s: String,
        start: Span,
    ) -> Result<Expression, ParseError> {
        if !s.contains("${") {
            return Ok(self.make_expr(ExpressionKind::StringLiteral(s), start));
        }

        let mut parts = vec![];
        let mut remaining = s.as_str();

        while let Some(idx) = remaining.find("${") {
            if idx > 0 {
                parts.push(StringPart::Literal(remaining[..idx].to_string()));
            }
            remaining = &remaining[idx + 2..];

            let end = remaining
                .find('}')
                .ok_or(self.error("Unterminated string interpolation"))?;
            let expr_str = &remaining[..end];
            remaining = &remaining[end + 1..];

            // Parse interpolated expression
            let expr_offset = s.len() - remaining.len();
            let expr = self.parse_interpolated_expression_inner(expr_str, start, expr_offset)?;
            parts.push(StringPart::Expression(Box::new(expr)));
        }

        if !remaining.is_empty() {
            parts.push(StringPart::Literal(remaining.to_string()));
        }

        Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), start))
    }

    /// Parse a single interpolated expression within a string literal.
    /// Isolates re-entrant lexer + parser invocation with proper error remapping.
    ///
    /// # Arguments
    /// * `expr_str` - The expression code to parse (without `${` and `}`)
    /// * `string_start` - Span of the containing string literal in source
    /// * `expr_offset` - Byte offset of expression start within the string content
    ///
    /// # Returns
    /// Parsed expression with spans remapped to source coordinates
    pub(super) fn parse_interpolated_expression_inner(
        &self,
        expr_str: &str,
        string_start: Span,
        expr_offset: usize,
    ) -> Result<Expression, ParseError> {
        let expr_tokens = axle_lexer::tokenize(expr_str).map_err(|lex_errors| {
            use crate::error::lex_errors_to_parse_error;
            // The sub-expression spans the bytes `[0, expr_str.len())` in
            // sub-lexer coordinates; `remap_sub_parser_span` lifts those
            // back to source coordinates. A real fallback covers the case
            // where the lexer reports no positioned error.
            let expr_len = u32::try_from(expr_str.len()).unwrap_or(u32::MAX);
            let fallback = Span::new(0, expr_len);
            let err = lex_errors_to_parse_error(lex_errors, fallback);
            self.remap_sub_parser_span(err, string_start, expr_offset)
        })?;
        let mut sub_parser = Parser::new(expr_tokens);
        sub_parser
            .parse_expression()
            .map_err(|err| self.remap_sub_parser_span(err, string_start, expr_offset))
    }

    /// Remap error span from sub-parser coordinates to source coordinates
    /// Used for string interpolation and similar nested parsing contexts
    ///
    /// # Arguments
    /// * `err` - ParseError with span relative to sub-parser
    /// * `string_start` - Span of the string literal in source
    /// * `expr_offset` - Byte offset of expression within string content
    pub(super) fn remap_sub_parser_span(
        &self,
        mut err: ParseError,
        string_start: Span,
        expr_offset: usize,
    ) -> ParseError {
        // Map error span from expr_str coordinates back to source coordinates
        // offset = string_start.start (quote pos) + 1 (past quote) + expr_offset (position in string)
        // SAFETY: String content size never exceeds u32::MAX in practice.
        // Axle enforces a 4 GiB file size limit via Span using u32.
        let expr_offset_u32 = u32::try_from(expr_offset).unwrap_or(u32::MAX);
        let base_offset = string_start
            .start()
            .saturating_add(1)
            .saturating_add(expr_offset_u32);
        let primary = err.span.primary();
        err.span = Span::with_source(
            primary.source,
            primary.start.saturating_add(base_offset),
            primary.end.saturating_add(base_offset),
        );
        err
    }
}
