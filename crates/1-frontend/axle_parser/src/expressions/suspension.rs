//! `await` and `async { }` as expressions.
//!
//! Entry: the cursor on the `await` or `async` keyword. Exit: the node that
//! wraps the handle or the block; sema decides what may be awaited where.

use axle_ast::expression::{Expression, ExpressionKind, PREFIX_BINDING_POWER};
use axle_ast::Span;
use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The word after `await` that starts the refused `await all <expr>` form.
const WORD_ALL: &str = "all";

impl Parser {
    /// Parse `await expr` — block until the handle resolves.
    ///
    /// `await all <expr>` is refused with a hint naming `Future::all`, the one
    /// way to join a set of futures. A handle variable literally named `all`,
    /// written as `await all` with nothing after, is the plain await.
    pub(super) fn parse_await_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance();
        if self.starts_await_all() {
            return Err(self.error_hint(messages::ERR_AWAIT_ALL, messages::HINT_AWAIT_ALL));
        }
        let handle = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::Await(handle), span))
    }

    /// `true` when the cursor is on an identifier spelled `all` followed by a
    /// token that can start an expression. A terminator right after (`;`, `)`,
    /// `}`, `]`, `,`, end of input) means `all` stands alone as an ordinary
    /// operand.
    fn starts_await_all(&self) -> bool {
        matches!(self.peek(), Token::Identifier(name) if name == WORD_ALL)
            && !matches!(
                self.peek_ahead(1),
                Token::Semicolon
                    | Token::RParen
                    | Token::RBrace
                    | Token::RBracket
                    | Token::Comma
                    | Token::Eof
            )
    }

    /// Parse `async { block }` — an asynchronous block expression.
    pub(super) fn parse_async_block_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance();
        if !self.check(&Token::LBrace) {
            return Err(self.error(messages::ERR_EXPECTED_LBRACE_AFTER_ASYNC));
        }
        let block = self.parse_block()?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::AsyncBlock(block), span))
    }
}
