//! Expression parsing — Pratt parser entry and thematic atoms.
//!
//! The Pratt driver (`parse_expression` / `parse_expression_bp`) lives
//! here. Every thematic sub-parser lives in a sibling module:
//!
//! - [`infix`] — infix operators (binary, assignment, ternary, cast,
//!   type-check)
//! - [`prefix`] — `parse_prefix` dispatcher + the leaves it builds itself
//! - [`name`] — a name: variable, struct literal, generic path head
//! - [`unary`] — sign- or word-led forms: `-x`, `*p`, `++i`, `...a`, `spawn f()`
//! - [`array_literal`] — `[a, ...b]`
//! - [`ownership_verb`] — `share`, `copy`, `own`, `mut` and their operand
//! - [`suspension`] — `await`
//! - [`postfix`] — postfix (call, `.`, `?.`, `[]`, `++`/`--`) + call
//!   argument lists
//! - [`alloc`] — `new`
//! - [`lambda`] — paren/tuple/lambda disambiguation + lambda shapes
//! - [`strings`] — string literals and `"${…}"` interpolation
//! - [`match_expr`] — `match` as an expression

mod alloc;
mod array_literal;
mod infix;
mod lambda;
mod match_expr;
mod name;
mod ownership_verb;
mod postfix;
mod prefix;
mod primitive_type;
mod strings;
mod struct_literal;
mod suspension;
mod unary;

#[cfg(test)]
mod ownership_verbs_tests;
#[cfg(test)]
mod primitive_type_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unzeroed_array_tests;

use std::mem;

use axle_ast::expression::{Expression, ExpressionKind};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::operator::{infix_binding_power, postfix_binding_power};
use crate::parser::{Nesting, Parser, Speculation};

/// Operators other languages spell as words, with the symbol each is written as
/// here. A word right after a finished operand can only be one of them: two
/// names side by side are never an expression.
pub(crate) const WORD_OPERATORS: [(&str, &str); 2] = [("and", "&&"), ("or", "||")];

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
        self.with_depth(Nesting::Expression, |p| p.parse_expression_bp_inner(min_bp))
    }

    /// The loop below folds `left` one link at a time (an operator, a selector, a
    /// call, a `catch`), so a long chain deepens the tree without the parser ever
    /// recursing. Each fold is counted against the chain bound: that, not the
    /// recursion depth, is what bounds the tree this loop can build.
    fn parse_expression_bp_inner(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let mut left = self.parse_prefix()?;
        let mut links = 0;

        loop {
            let token = self.peek();

            if let Some(bp) = postfix_binding_power(token) {
                if bp < min_bp {
                    break;
                }
                self.count_chain_link(&mut links)?;
                left = self.parse_postfix(left)?;
                continue;
            }

            // A `?` in propagation position is refused by name. `?` is the
            // absence family's glyph — `?.` reads a member of a present
            // receiver, `??` supplies a value for an absent one — and a failure
            // does not belong to it: a failure leaves the frame, it does not
            // produce a value. The enclosing `!` error set already declares it,
            // so the site has nothing to mark. Refused here rather than left to
            // the ternary that shares this token, whose "expected `:`" would
            // name the wrong cause.
            if matches!(token, Token::Question) && self.question_is_propagate() {
                return Err(self.error_hint(
                    messages::ERR_POSTFIX_QUESTION_UNSUPPORTED,
                    messages::HINT_POSTFIX_QUESTION,
                ));
            }

            // `expr catch e { … }` inline catch. The expression-position `catch`
            // has no `: Type` (it catches everything), distinguishing it from the
            // statement `try … catch e : T` (parsed in `parse_try`). `_` lexes as an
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
                self.count_chain_link(&mut links)?;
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
                match self.with_speculation(|p| p.try_parse_turbofish_call(callee)) {
                    Speculation::Fit(call) => {
                        self.count_chain_link(&mut links)?;
                        left = call;
                        continue;
                    }
                    Speculation::Refused(e) => return Err(e),
                    Speculation::NoFit => {}
                }
            }

            let operator = self.peek();
            if let Some((l_bp, r_bp)) = infix_binding_power(operator) {
                if l_bp < min_bp {
                    break;
                }
                let operator = operator.clone();
                self.count_chain_link(&mut links)?;
                left = self.parse_infix(left, operator, r_bp, start)?;
                continue;
            }

            // A postfix `!` after a completed expression is the reserved
            // capture-into-`Result` surface. The prefix `!` is consumed in
            // `parse_prefix` and `!=` lexes as a single `NotEqual`, so a
            // `Token::Not` reaching here is always a trailing `!` — reject it at the
            // `!` with a signposted diagnostic rather than "expected `;`".
            if self.check(&Token::Not) {
                // `println!(…)` is a macro call in another language; here there are
                // no macros, and the `!` after a bare name is that call's.
                if matches!(self.peek_ahead(1), Token::LParen | Token::LBracket) {
                    if let ExpressionKind::Identifier(name) = &left.kind {
                        return Err(self.error_hint(
                            &messages::macro_call(name),
                            &messages::macro_call_hint(name),
                        ));
                    }
                }
                return Err(self.error_hint(
                    messages::ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED,
                    messages::HINT_POSTFIX_BANG_CAPTURE,
                ));
            }

            if let Token::Identifier(word) = self.peek() {
                if let Some((_, symbol)) =
                    WORD_OPERATORS.iter().find(|(spelled, _)| spelled == word)
                {
                    return Err(self.error_hint(
                        &messages::word_operator(word, symbol),
                        messages::HINT_WORD_OPERATOR,
                    ));
                }
            }

            break;
        }

        Ok(left)
    }

    /// `true` when the `?` at the cursor sits in propagation position rather
    /// than opening the ternary `? … :` — the tokens that can never begin a
    /// ternary then-branch. Only that reading is refused, so every ternary
    /// parses as it always did.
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
