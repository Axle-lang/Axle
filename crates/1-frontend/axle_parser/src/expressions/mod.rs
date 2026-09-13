//! Expression parsing — Pratt parser entry and thematic atoms.
//!
//! The Pratt driver (`parse_expression` / `parse_expression_bp`) lives
//! here. Every thematic sub-parser lives in a sibling module:
//!
//! - [`infix`] — infix operators (binary, assignment, ternary, cast,
//!   type-check)
//! - [`prefix`] — `parse_prefix` dispatcher + atoms (literals, ident,
//!   unary, array, struct-init, async primitives)
//! - [`postfix`] — postfix (call, `.`, `?.`, `[]`, `++`/`--`) + call
//!   argument lists
//! - [`alloc`] — `new`, `malloc`
//! - [`lambda`] — paren/tuple/lambda disambiguation + lambda shapes
//! - [`strings`] — string literals and `"${…}"` interpolation
//! - [`match_expr`] — `match` as an expression

mod alloc;
mod infix;
mod lambda;
mod match_expr;
mod postfix;
mod prefix;
mod strings;
mod struct_literal;

#[cfg(test)]
mod tests;

use std::mem;

use axle_ast::{Expression, ExpressionKind};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::operator::{infix_binding_power, postfix_binding_power};
use crate::parser::Parser;

/// Binding power for unary prefix operators (`*`, `&`, `++`, `--`).
pub(super) const PREFIX_BINDING_POWER: u8 = 27;

/// Binding power of the postfix `expr catch e { … }`. Lower than every
/// operator (the loosest binding) so the inline catch wraps the whole
/// preceding expression; ≥1 so it still attaches at an assignment value
/// position (`= expr`, right bp 1).
const CATCH_BINDING_POWER: u8 = 1;

impl Parser {
    /// Parse expression (entry point).
    ///
    /// Every bracketed context — a call's arguments, an index, a group, an
    /// array element — comes through here, and that is what clears the
    /// head-position restriction: inside brackets a `{` cannot be a body, so
    /// `if f(P { a: 1 }) { }` reads its literal while the head it sits in
    /// stays restricted. See [`Parser::brace_opens_block`].
    pub fn parse_expression(&mut self) -> Result<Expression, ParseError> {
        let restricted = mem::replace(&mut self.brace_opens_block, false);
        let parsed = self.parse_expression_bp(0);
        self.brace_opens_block = restricted;
        parsed
    }

    /// The expression at the head of a construct whose body is a block — a
    /// condition, a scrutinee, an iterable.
    ///
    /// `parenthesised` says whether the caller has already consumed the `(`
    /// that ends the ambiguity: `if (P { a: 1 }.ok) { }` names a literal and
    /// `if P { }` names an identifier followed by the body, and the bracket is
    /// the only thing that separates the two readings.
    pub(crate) fn parse_head_expression(
        &mut self,
        parenthesised: bool,
    ) -> Result<Expression, ParseError> {
        if parenthesised {
            return self.parse_expression();
        }
        let restricted = mem::replace(&mut self.brace_opens_block, true);
        let parsed = self.parse_expression_bp(0);
        self.brace_opens_block = restricted;
        parsed
    }

    /// Parse a turbofish call `f<T, …>(args)` — the callee is already
    /// parsed; this consumes the explicit `<…>` type arguments and the
    /// argument list. Errors (which roll the speculation back) when the
    /// `<…>` is not immediately followed by `(`.
    fn try_parse_turbofish_call(&mut self, callee: Expression) -> Result<Expression, ParseError> {
        let generic_args = self.maybe_parse_type_args()?;
        if generic_args.is_empty() {
            return Err(self.error(messages::ERR_UNEXPECTED_POSTFIX));
        }
        self.expect(Token::LParen)?;
        let args = self.parse_call_args_content()?;
        let span = callee.span.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::FunctionCall {
                callee: Box::new(callee),
                args,
                generic_args,
            },
            span,
        ))
    }

    /// Parse expression with binding power (Pratt parser — main loop). The
    /// public entry bounds recursion depth ([`with_depth`]) so deeply-nested
    /// input returns a `ParseError` rather than overflowing the stack.
    pub fn parse_expression_bp(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
        self.with_depth(|p| p.parse_expression_bp_inner(min_bp))
    }

    fn parse_expression_bp_inner(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let mut left = self.parse_prefix()?;

        loop {
            let token = self.peek().clone();

            if let Some(bp) = postfix_binding_power(&token) {
                if bp < min_bp {
                    break;
                }
                left = self.parse_postfix(left)?;
                continue;
            }

            // `expr?` postfix error-propagation. `?` stays the ternary
            // infix by default; it binds as postfix-propagate only when
            // the next token cannot continue a ternary then-branch
            // (conservative FOLLOW set → zero regression on ternaries).
            if matches!(token, Token::Question) && self.question_is_propagate() {
                self.advance(); // consume '?'
                let span = start.merge(self.previous_span());
                left = self.make_expr(ExpressionKind::TryPropagate(Box::new(left)), span);
                continue;
            }

            // `expr catch e { … }` inline catch. The expression-position
            // `catch` has no `: Type` (it catches everything), which
            // distinguishes it from the statement `try … catch e : T`
            // (parsed inside `parse_try`, never here). `_` lexes as an
            // identifier, so a `_` binding maps to "catch, discard name".
            //
            // It binds looser than every operator (bp `CATCH_BINDING_POWER`
            // = 1) so `a + b catch e { … }` handles the whole `a + b`,
            // not just `b`; at an assignment value position (`= expr`,
            // r_bp 1) it still attaches to the value.
            if matches!(token, Token::Catch) {
                if CATCH_BINDING_POWER < min_bp {
                    break;
                }
                self.advance(); // consume 'catch'
                let name = self.expect_identifier()?;
                let binding = if name == "_" { None } else { Some(name) };
                let handler = self.parse_block()?;
                let span = start.merge(self.previous_span());
                left = self.make_expr(
                    ExpressionKind::CatchExpr {
                        body: Box::new(left),
                        binding,
                        handler,
                    },
                    span,
                );
                continue;
            }

            // Turbofish `f<T>(…)`: a generic call with explicit type
            // arguments. Only attempted when `left` is a callable name and
            // the `<…>` is immediately followed by `(`; otherwise the
            // speculation rolls back and `<` stays the comparison operator.
            if matches!(token, Token::Less)
                && matches!(
                    left.kind,
                    ExpressionKind::Identifier(_) | ExpressionKind::ScopedPath { .. }
                )
            {
                let callee = left.clone();
                if let Ok(call) = self.with_speculation(|p| p.try_parse_turbofish_call(callee)) {
                    left = call;
                    continue;
                }
            }

            if let Some((l_bp, r_bp)) = infix_binding_power(&token) {
                if l_bp < min_bp {
                    break;
                }
                left = self.parse_infix(left, token, r_bp, start)?;
                continue;
            }

            // A postfix `!` following a completed expression is the reserved
            // capture-into-`Result` surface. The prefix `!` (logical not) is
            // consumed in `parse_prefix` before this loop, and `!=` lexes as a
            // single `NotEqual` token, so a `Token::Not` reaching here is always
            // a trailing `!`. Reject it at the `!` itself with a signposted
            // diagnostic rather than leaving it to surface as "expected `;`".
            if matches!(token, Token::Not) {
                return Err(self.error_hint(
                    messages::ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED,
                    messages::HINT_POSTFIX_BANG_CAPTURE,
                ));
            }

            break;
        }

        Ok(left)
    }

    /// `true` when a `?` at the cursor is the postfix error-propagation
    /// operator rather than the ternary `? … :`. Conservative: only the
    /// tokens that can never begin a ternary then-branch trigger it, so
    /// every existing ternary keeps parsing as before. Chaining a
    /// propagation into a binary operator therefore needs parentheses
    /// (`(read()?) + 1`), matching the Rust/Swift terminal-`?` idiom.
    fn question_is_propagate(&self) -> bool {
        matches!(
            self.peek_ahead(1),
            Token::Semicolon
                | Token::RParen
                | Token::RBracket
                | Token::RBrace
                | Token::Comma
                | Token::Dot
                | Token::SafeNav
                | Token::Eof
        )
    }
}
