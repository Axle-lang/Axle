//! String literals and `"Hello ${name}!"` interpolation.
//!
//! A `${…}` hole is a second program written inside a token, and it is read
//! by a second lexer and a second parser. Both of them start counting from
//! zero, so what they produce belongs to the hole and not to the file: a
//! span that addresses byte 3 of `a + b`, and a node id somebody else in
//! this file already answers to.
//!
//! Entry/exit: the hole's tokens are moved into the enclosing file's
//! coordinates before a parser ever sees them, and the sub-parser mints its
//! ids from this parser's counter. What comes back therefore means, in both
//! namespaces, what every consumer of a span or an id reads it to mean.

use axle_ast::expression::{Expression, ExpressionKind, StringPart};
use axle_ast::Span;

use crate::error::ParseError;
use crate::messages;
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
            // Read here and not after the hole is consumed: what is wanted
            // is where the expression *begins*, and taking the closing `}`
            // off `remaining` moves the only thing that measured it.
            let hole_start = s.len() - remaining.len();

            let end = hole_end(remaining)
                .ok_or_else(|| self.error(messages::ERR_UNTERMINATED_INTERPOLATION))?;
            let expr_str = &remaining[..end];
            remaining = &remaining[end + 1..];

            let base = hole_offset(start, s.len(), hole_start);
            let expr = self.parse_interpolated_expression(expr_str, start, base)?;
            parts.push(StringPart::Expression(Box::new(expr)));
        }

        if !remaining.is_empty() {
            parts.push(StringPart::Literal(remaining.to_string()));
        }

        Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), start))
    }

    /// Parse one `${…}` hole, and hand back an expression that belongs to
    /// the file the string was written in.
    ///
    /// `base` is where the hole's first byte sits in that file, or `None`
    /// when [`hole_offset`] could not line the two coordinate spaces up.
    fn parse_interpolated_expression(
        &mut self,
        expr_str: &str,
        literal: Span,
        base: Option<u32>,
    ) -> Result<Expression, ParseError> {
        use crate::error::lex_errors_to_parse_error;

        let mut tokens = axle_lexer::tokenize(expr_str).map_err(|lex_errors| {
            // The hole did not tokenise, so there is no token to carry a
            // position: the fallback covers it whole, and is relocated on
            // the same path as the tokens below.
            let whole = Span::new(0, u32::try_from(expr_str.len()).unwrap_or(u32::MAX));
            let err = lex_errors_to_parse_error(lex_errors, whole);
            relocate(err, literal, base)
        })?;
        for t in &mut tokens {
            t.span = in_file(t.span, literal, base);
        }

        self.with_sub_parser(tokens, Parser::parse_whole_hole)
            .map_err(|err| relocate(err, literal, base))
    }

    /// One expression that spans the whole hole. `"${a b}"` is refused at `b`:
    /// an expression parser stops where the expression ends, and whatever the
    /// hole holds after it would otherwise vanish from the program unread.
    fn parse_whole_hole(&mut self) -> Result<Expression, ParseError> {
        let expr = self.parse_expression()?;
        if !self.is_at_end() {
            let leftover = self.peek();
            return Err(self.error(&messages::trailing_in_interpolation(&leftover)));
        }
        Ok(expr)
    }
}

/// Byte offset of the `}` that closes a hole whose first byte starts
/// `content`, or `None` when none does.
///
/// A `}` inside a nested string or character literal, or one that
/// closes a brace the hole itself opened, belongs to the hole's expression:
/// ending at the first `}` would cut `"${ f("}") }"` in the wrong place and
/// hand the expression parser half a program.
fn hole_end(content: &str) -> Option<usize> {
    let bytes = content.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            quote @ (b'"' | b'\'') => i = past_quoted(bytes, i, quote),
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => match depth.checked_sub(1) {
                Some(outer) => {
                    depth = outer;
                    i += 1;
                }
                None => return Some(i),
            },
            _ => i += 1,
        }
    }
    None
}

/// Index just past the literal opened by `quote` at `open`, honouring
/// backslash escapes; the end of `bytes` when it never closes.
fn past_quoted(bytes: &[u8], open: usize, quote: u8) -> usize {
    let mut i = open + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            byte if byte == quote => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Where the hole opening at `hole_start` in the literal's decoded content
/// was written in the file, or `None` when the two coordinate spaces cannot
/// be lined up.
///
/// They line up exactly when the literal carries no escape: what is on the
/// page is then the content plus its two delimiters, and one byte of content
/// is one byte of source. An escape breaks it — `\n` is two bytes written and
/// one byte decoded — and the parser is handed only the decoded content, so
/// nothing is left to count the difference with.
///
/// Answering `None` there is the conservative direction: the caller falls
/// back to the literal's own span, which is coarse and true, where a computed
/// offset would be precise and point at an unrelated part of the file — a
/// diagnostic underlining the wrong construct, and a tool slicing the source
/// by it reading bytes that belong to something else.
fn hole_offset(literal: Span, content_len: usize, hole_start: usize) -> Option<u32> {
    let written = u32::try_from(content_len).ok()?.checked_add(2)?;
    if literal.len() != written {
        return None;
    }
    let hole = u32::try_from(hole_start).ok()?;
    literal.start().checked_add(1)?.checked_add(hole)
}

/// One span, moved out of the hole's coordinates and into the file's.
fn in_file(span: Span, literal: Span, base: Option<u32>) -> Span {
    let Some(base) = base else {
        return literal;
    };
    let at = span.primary();
    Span::with_source(
        literal.source(),
        base.saturating_add(at.start),
        base.saturating_add(at.end),
    )
}

/// [`in_file`] on an error's span — the path a failure inside the hole takes
/// to the place the reader has to go and look.
fn relocate(mut err: ParseError, literal: Span, base: Option<u32>) -> ParseError {
    err.span = in_file(err.span, literal, base);
    err
}
