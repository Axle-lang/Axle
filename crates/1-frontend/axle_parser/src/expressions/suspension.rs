//! `await` as an expression.
//!
//! Entry: the cursor on the `await` keyword. Exit: the node that wraps the
//! handle; sema decides what may be awaited where.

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
    /// way to join a set of futures. A handle variable literally named `all` is
    /// awaited like any other.
    pub(super) fn parse_await_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance();
        if self.starts_await_all() {
            return Err(self.error_hint(messages::ERR_AWAIT_ALL, messages::HINT_AWAIT_ALL));
        }
        let handle = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::Await(handle), span))
    }

    /// `true` when the cursor is on an identifier spelled `all` followed by the
    /// set it would join, a name or an array literal. Before anything else
    /// (`all.timeout(ms)`, `all(xs)`, `all[i]`, `all + 1`, `all;`) it is the
    /// author's own name.
    fn starts_await_all(&self) -> bool {
        let follows = matches!(self.peek(), Token::Identifier(name) if name == WORD_ALL)
            .then(|| self.peek_ahead(1));
        match follows {
            Some(Token::Identifier(_)) => true,
            Some(Token::LBracket) => self.brackets_hold_a_list(1),
            Some(_) | None => false,
        }
    }

    /// Whether the brackets opened `offset` tokens ahead can only be an array
    /// literal: empty, or holding a spread or a comma of their own. One plain
    /// value between them is an index.
    fn brackets_hold_a_list(&self, offset: usize) -> bool {
        let first = offset + 1;
        if matches!(self.peek_ahead(first), Token::RBracket | Token::DotDotDot) {
            return true;
        }
        let mut open = 1_usize;
        for ahead in first.. {
            match self.peek_ahead(ahead) {
                Token::LBracket | Token::LParen | Token::LBrace => open += 1,
                Token::RBracket | Token::RParen | Token::RBrace => open -= 1,
                Token::Comma if open == 1 => return true,
                Token::Eof => return false,
                _ => {}
            }
            if open == 0 {
                return false;
            }
        }
        false
    }
}
