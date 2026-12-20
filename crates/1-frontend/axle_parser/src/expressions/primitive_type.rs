//! A primitive type keyword heading an expression: the typed array
//! constructor `T[count]` / `T[count](value)`, and the head of a member path
//! (`i8::from(x)`, `u8::MAX`), whose call or access the postfix loop builds.

use axle_ast::expression::{Expression, ExpressionKind, PrimitiveTypeName};
use axle_ast::Span;
use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The primitive a type token names when it heads a member path. `None` for a
/// token that is not one (`bool` and `string` carry no members).
pub(super) fn primitive_of_token(token: &Token) -> Option<PrimitiveTypeName> {
    match token {
        Token::TypeI8 => Some(PrimitiveTypeName::I8),
        Token::TypeI16 => Some(PrimitiveTypeName::I16),
        Token::TypeI32 => Some(PrimitiveTypeName::I32),
        Token::TypeI64 => Some(PrimitiveTypeName::I64),
        Token::TypeU8 => Some(PrimitiveTypeName::U8),
        Token::TypeU16 => Some(PrimitiveTypeName::U16),
        Token::TypeU32 => Some(PrimitiveTypeName::U32),
        Token::TypeU64 => Some(PrimitiveTypeName::U64),
        Token::TypeF32 => Some(PrimitiveTypeName::F32),
        Token::TypeF64 => Some(PrimitiveTypeName::F64),
        Token::TypeChar => Some(PrimitiveTypeName::Char),
        _ => None,
    }
}

impl Parser {
    /// Whether `token` is a numeric type or `char` heading a member path such
    /// as `i8::from(x)` or `u8::MAX`.
    pub(super) fn at_primitive_member_head(&self, token: &Token) -> bool {
        primitive_of_token(token).is_some()
            && matches!(self.peek_ahead(1), Token::Dot | Token::ColonColon)
    }

    /// Whether `token` is a type keyword with a `[` after it: the typed array
    /// constructor `T[count]`. `bool` and `string` take part here and not in a
    /// member path, since they carry no members.
    pub(super) fn at_typed_array_constructor(&self, token: &Token) -> bool {
        let is_type_keyword = matches!(token, Token::TypeBoolean | Token::TypeString)
            || primitive_of_token(token).is_some();
        is_type_keyword && matches!(self.peek_ahead(1), Token::LBracket)
    }

    /// Consume a primitive type token heading a member path; the caller saw
    /// [`Self::at_primitive_member_head`] accept it.
    pub(super) fn parse_primitive_type_head(
        &mut self,
        token: &Token,
        start: Span,
    ) -> Result<Expression, ParseError> {
        let Some(name) = primitive_of_token(token) else {
            return Err(self.error(&messages::unexpected_in_expression(token)));
        };
        if matches!(self.peek_ahead(1), Token::Dot) {
            return Err(self.dotted_type_static(name));
        }
        self.advance();
        Ok(self.make_expr(ExpressionKind::PrimitiveType(name), start))
    }

    /// The refusal of `i8.from(x)`: the statics of a type are reached with `::`.
    /// The cursor is on the type keyword and the `.` follows it.
    fn dotted_type_static(&self, name: PrimitiveTypeName) -> ParseError {
        let member = match self.peek_ahead(2) {
            Token::Identifier(member) => member,
            _ => String::from("member"),
        };
        let type_name = name.spelling();
        ParseError::with_hint(
            messages::type_statics_spelling(type_name, &member),
            self.current_span(),
            messages::hint_type_statics_spelling(type_name, &member),
        )
    }

    /// Parse a typed array constructor.
    ///
    /// Two shapes:
    /// * `T[count]`        — zero / `false` / `null` fill (default).
    /// * `T[count](value)` — every slot initialised to `value`.
    ///
    /// `T` is one of the primitive type keywords (`i32`, `bool`, …).
    /// The type keyword is on the cursor on entry; this helper consumes
    /// the type, `[`, the size expression, `]`, then optionally
    /// `(` value `)`.
    pub(super) fn parse_typed_array_constructor(
        &mut self,
        start: Span,
    ) -> Result<Expression, ParseError> {
        let elem_token = self.peek().clone();
        self.advance();
        self.expect(Token::LBracket)?;
        let count = self.parse_expression()?;
        self.expect(Token::RBracket)?;

        let value = if self.match_token(&Token::LParen) {
            let v = self.parse_expression()?;
            self.expect(Token::RParen)?;
            v
        } else {
            self.synth_type_default(&elem_token, start)?
        };

        Ok(self.make_expr(
            ExpressionKind::ArrayRepeat {
                value: Box::new(value),
                count: Box::new(count),
            },
            start,
        ))
    }

    /// Synthesise the language-level default value for a primitive
    /// type token. Used by `T[N]` (no explicit fill argument) so the
    /// HIR still carries a concrete value into codegen — no special
    /// "uninitialised" sentinel required.
    fn synth_type_default(
        &mut self,
        ty_token: &Token,
        span: Span,
    ) -> Result<Expression, ParseError> {
        let kind = match ty_token {
            Token::TypeI8
            | Token::TypeI16
            | Token::TypeI32
            | Token::TypeI64
            | Token::TypeU8
            | Token::TypeU16
            | Token::TypeU32
            | Token::TypeU64 => ExpressionKind::IntLiteral(0),
            Token::TypeF32 | Token::TypeF64 => ExpressionKind::FloatLiteral(0.0),
            Token::TypeBoolean => ExpressionKind::BoolLiteral(false),
            Token::TypeChar => ExpressionKind::CharLiteral('\0'),
            Token::TypeString => ExpressionKind::StringLiteral(String::new()),
            // The caller dispatches only the type keywords named above.
            _ => return Err(self.error(&messages::unexpected_in_expression(ty_token))),
        };
        // Mint a fresh id via `make_expr` — never a literal `NodeId::new(0)`,
        // which collides with the first parsed node and with every other
        // synthesized fill (the fresh-id-per-node invariant `make_expr` upholds).
        Ok(self.make_expr(kind, span))
    }
}
