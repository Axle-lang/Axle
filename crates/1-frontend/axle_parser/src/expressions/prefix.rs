//! Prefix-side expression parsing: `parse_prefix` dispatcher plus the
//! leaf it builds itself. Everything with a body of its own lives beside it:
//! `name.rs`, `unary.rs`, `array_literal.rs`, `ownership_verb.rs` and
//! `suspension.rs`.
//!
//! Entry: the cursor on the first token of an expression. Exit: the cursor
//! after the atom; the postfix loop in `postfix.rs` continues from there.

use axle_ast::expression::{Expression, ExpressionKind, UnaryOp};
use axle_ast::Span;
use axle_lexer::token::kw;
use axle_lexer::Token;

use super::ownership_verb::OwnershipVerb;
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Parse one prefix expression. The arms are grouped by what starts it:
    /// a leaf, a name, a grouping, a sign, a keyword, a type keyword.
    pub fn parse_prefix(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        match self.peek() {
            &Token::IntLiteral(v) => self.parse_leaf(ExpressionKind::IntLiteral(v.into()), start),
            &Token::FloatLiteral(v) => self.parse_leaf(ExpressionKind::FloatLiteral(v), start),
            &Token::CharLiteral(c) => self.parse_leaf(ExpressionKind::CharLiteral(c), start),
            Token::True => self.parse_leaf(ExpressionKind::BoolLiteral(true), start),
            Token::False => self.parse_leaf(ExpressionKind::BoolLiteral(false), start),
            Token::Null => self.parse_leaf(ExpressionKind::NullLiteral, start),
            Token::SelfKw => self.parse_leaf(ExpressionKind::SelfExpr, start),
            Token::StringLiteral(text) => {
                let text = text.clone();
                self.advance();
                self.parse_string(&text, start)
            }
            // A legal identifier in expression position: a field or a local
            // named `ptr`.
            Token::Ptr => {
                let name = ExpressionKind::Identifier(kw::PTR.to_string());
                self.parse_leaf(name, start)
            }

            Token::Identifier(name) => {
                let name = name.clone();
                self.parse_name_led(&name, start)
            }
            // Reserved for the parameter prefix, so in an expression each word
            // can only be the grant a call site writes.
            Token::Own => self.parse_ownership_verb(OwnershipVerb::Own, start),
            Token::Mut => self.parse_ownership_verb(OwnershipVerb::Mut, start),

            Token::LParen => self.parse_paren_or_tuple_or_lambda(),
            Token::LBracket => self.parse_array_literal(),

            Token::Minus => self.parse_unary(UnaryOp::Negate, start),
            Token::Not => self.parse_unary(UnaryOp::LogicalNot, start),
            Token::Tilde => self.parse_unary(UnaryOp::BitNot, start),
            Token::Star => self.parse_operand_form(ExpressionKind::Dereference, start),
            Token::Ampersand => self.parse_operand_form(ExpressionKind::AddressOf, start),
            Token::PlusPlus => self.parse_operand_form(ExpressionKind::PreIncrement, start),
            Token::MinusMinus => self.parse_operand_form(ExpressionKind::PreDecrement, start),
            // `parse_array_element` consumes a literal's `...` before this runs,
            // so reaching here means it is misplaced (`let x = ...a;`). It is
            // parsed anyway so sema can reject it with a pointed E0735.
            Token::DotDotDot => self.parse_whole_expression_form(ExpressionKind::Spread, start),

            Token::Spawn => self.parse_whole_expression_form(ExpressionKind::Spawn, start),
            Token::Await => self.parse_await_expr(start),
            Token::New => self.parse_new(),
            Token::Match => self.parse_match_expr(),
            Token::SizeOf => self.parse_sizeof(),
            Token::OffsetOf => self.parse_offsetof(),

            // `i8::from(x)`, `u8::MAX`: the postfix loop builds the call or
            // the access.
            token if self.at_primitive_member_head(token) => {
                let type_name = token.clone();
                self.parse_primitive_type_head(&type_name, start)
            }
            // `T[count]` / `T[count](value)`: the only place a type keyword
            // appears in expression position besides a member head.
            token if self.at_typed_array_constructor(token) => {
                self.parse_typed_array_constructor(start)
            }

            token => Err(self.error(&messages::unexpected_in_expression(token))),
        }
    }

    /// Consume one token and build the node it is on its own.
    fn parse_leaf(&mut self, kind: ExpressionKind, start: Span) -> Result<Expression, ParseError> {
        self.advance();
        Ok(self.make_expr(kind, start))
    }
}
