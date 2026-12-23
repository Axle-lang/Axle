//! An expression that starts with a plain name: a variable, a struct literal,
//! the head of a generic path (`Box<i32>::kind`), an ownership verb with its
//! operand, or the refused Python `not x`.
//!
//! Entry: the cursor on an identifier. Exit: the node the name heads; the
//! postfix loop continues from there.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::Span;
use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::{Parser, Speculation};

/// The word that is Python's negation, refused with a pointer to `!`.
const WORD_NOT: &str = "not";

impl Parser {
    /// An expression that starts with a plain name: an ownership verb with its
    /// operand, a refused `not x`, or an ordinary name.
    pub(super) fn parse_name_led(
        &mut self,
        name: &str,
        start: Span,
    ) -> Result<Expression, ParseError> {
        if let Some(verb) = self.at_ownership_verb(name) {
            return self.parse_ownership_verb(verb, start);
        }
        // Two names side by side are never an expression, so the word can be
        // told from a function called `not`.
        if name == WORD_NOT && matches!(self.peek_ahead(1), Token::Identifier(_)) {
            return Err(self.error_hint(
                &messages::word_operator(WORD_NOT, "!"),
                messages::HINT_WORD_OPERATOR,
            ));
        }
        self.parse_identifier_expr()
    }

    /// Parse a name: a variable, a struct literal, or the head of a generic path.
    pub(super) fn parse_identifier_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let name = self.expect_identifier()?;

        // `Box<i32>::kindName` is the only writable form of a static on a
        // generic class, since only an instantiation has bodies. It is
        // speculated because `<` is also a comparison: requiring the `::` after
        // the list is what makes `a < b :: c` decidable, and the cursor rolls
        // back when it does not arrive.
        if self.check(&Token::Less) {
            match self.with_speculation(|p| p.try_parse_generic_path(&name, start)) {
                Speculation::Fit(path) => return Ok(path),
                Speculation::Refused(e) => return Err(e),
                Speculation::NoFit => {}
            }
        }

        // A `{` here is a struct literal everywhere except a head position,
        // where it opens the construct's body — see `Parser::brace_opens_block`.
        if self.check(&Token::LBrace) && !self.brace_opens_block {
            return match self.retired_async_block(&name, start) {
                Some(refusal) => Err(refusal),
                None => self.parse_struct_init(name, start),
            };
        }

        Ok(self.make_expr(ExpressionKind::Identifier(name), start))
    }

    /// `Name<A, B>::leaf` — the head of a path, given type arguments.
    ///
    /// Errors (rolling the speculation back) unless the `<…>` parses as a
    /// type-argument list **and** is followed by `::`. Both halves are
    /// required: without the first a comparison would be eaten, without the
    /// second `a < b` followed by anything else would be.
    ///
    /// Only the head takes arguments. A later link is an ordinary
    /// `ScopedPath` built by the postfix parser, which leaves the list empty.
    fn try_parse_generic_path(
        &mut self,
        name: &str,
        start: Span,
    ) -> Result<Expression, ParseError> {
        let generic_args = self.maybe_parse_type_args()?;
        if generic_args.is_empty() {
            return Err(self.error(messages::ERR_UNEXPECTED_POSTFIX));
        }
        self.expect(Token::ColonColon)?;
        let leaf = self.expect_identifier()?;
        let namespace = self.make_expr(ExpressionKind::Identifier(name.to_string()), start);
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::ScopedPath {
                namespace: Box::new(namespace),
                name: leaf,
                generic_args,
            },
            span,
        ))
    }
}
