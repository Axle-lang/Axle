//! Allocation expressions: `new ClassName(args)` and `new T[count]`.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::types::AxleType;
use axle_ast::{DataInit, Span};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::{Parser, Speculation};

/// The spelling of the retired `new shared C(..)` modifier.
const RETIRED_NEW_MODIFIER_SHARED: &str = "shared";

/// The modifier of `new unzeroed T[n]`.
const UNZEROED_ARRAY_MODIFIER: &str = "unzeroed";

impl Parser {
    /// The element type of `new T[count]` and the `[` that opens the count:
    /// `T` is any base type, generic arguments included (`Pair<i64, f64>`), and
    /// may itself be an array (`new i32[][n]` is `n` slots of `i32[]`).
    ///
    /// Tried before the class form, so a failure to find `[` is not an error but
    /// "this is `new C(..)`": the caller rewinds and takes the constructor path.
    fn parse_array_allocation_head(&mut self) -> Result<AxleType, ParseError> {
        let mut element_type = self.parse_base_type()?;
        let mut links = 0;
        while self.check(&Token::LBracket) && matches!(self.peek_ahead(1), Token::RBracket) {
            self.count_chain_link(&mut links)?;
            self.advance();
            self.advance();
            element_type = AxleType::Array {
                element_type: Box::new(element_type),
                size: None,
            };
        }
        self.expect(Token::LBracket)?;
        Ok(element_type)
    }

    /// Parse the count and closing `]` of `new T[count]`.
    fn finish_new_array(
        &mut self,
        element_type: AxleType,
        data_init: DataInit,
        start: Span,
    ) -> Result<Expression, ParseError> {
        let count = self.parse_expression()?;
        self.expect(Token::RBracket)?;
        Ok(self.make_expr(
            ExpressionKind::NewArray {
                element_type,
                count: Box::new(count),
                data_init,
            },
            start,
        ))
    }

    /// Consume the `unzeroed` of `new unzeroed T[n]` when it is the modifier.
    ///
    /// The word is a modifier only when a type follows it: `new unzeroed(…)` builds
    /// a class of that name and `new unzeroed[n]` an array of it, so neither is
    /// taken.
    fn take_data_init_modifier(&mut self) -> DataInit {
        let Token::Identifier(word) = self.peek() else {
            return DataInit::Zeroed;
        };
        let type_follows = matches!(self.peek_ahead(1), Token::Identifier(_))
            || Self::is_type_token(&self.peek_ahead(1));
        if word != UNZEROED_ARRAY_MODIFIER || !type_follows {
            return DataInit::Zeroed;
        }
        self.advance();
        DataInit::Unzeroed
    }

    /// Parse `sizeof<T>()`.
    ///
    /// The type argument is required. `sizeof()` with the type inferred
    /// from context would be a size the reader cannot see, at the one
    /// place a wrong size is a silent corruption — so it is spelled.
    pub(super) fn parse_sizeof(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::SizeOf)?;
        self.expect(Token::Less)?;
        let target_type = self.parse_type()?;
        self.expect_generic_close()?;
        self.expect(Token::LParen)?;
        self.expect(Token::RParen)?;
        Ok(self.make_expr(ExpressionKind::SizeOf(target_type), start))
    }

    /// Parse `offsetof(T, field)`.
    ///
    /// The field is an identifier in argument position and is **not** an
    /// expression: a record's field is not a binding in scope, so parsing
    /// one would resolve a name that does not exist and report on the
    /// wrong thing.
    pub(super) fn parse_offsetof(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::OffsetOf)?;
        self.expect(Token::LParen)?;
        let target_type = self.parse_type()?;
        self.expect(Token::Comma)?;
        let field = self.expect_identifier()?;
        self.expect(Token::RParen)?;
        Ok(self.make_expr(ExpressionKind::OffsetOf { target_type, field }, start))
    }

    /// Refuse `new shared C(..)`, pointing at `shared`.
    ///
    /// `shared` is an ordinary name, so `new shared(1)` builds a class of that
    /// name; only a second identifier after it is the retired modifier.
    fn refuse_retired_new_shared(&self) -> Result<(), ParseError> {
        let Token::Identifier(modifier) = self.peek() else {
            return Ok(());
        };
        if modifier != RETIRED_NEW_MODIFIER_SHARED {
            return Ok(());
        }
        let Token::Identifier(class_name) = self.peek_ahead(1) else {
            return Ok(());
        };
        Err(ParseError::with_hint(
            messages::ERR_NEW_SHARED_RETIRED,
            self.current_span(),
            messages::new_shared_retired_hint(&class_name),
        ))
    }

    /// Parse `new ClassName(args)` or `new T[count]`.
    pub(super) fn parse_new(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::New)?;
        // The word after `new`, which is the modifier when one is taken: where the
        // refusal below points, since it names that word.
        let modifier = self.current_span();
        let data_init = self.take_data_init_modifier();
        match self.with_speculation(Self::parse_array_allocation_head) {
            Speculation::Fit(element_type) => {
                return self.finish_new_array(element_type, data_init, start)
            }
            Speculation::Refused(error) => return Err(error),
            Speculation::NoFit => {}
        }
        if data_init == DataInit::Unzeroed {
            return Err(ParseError::with_hint(
                messages::ERR_UNZEROED_NEEDS_AN_ARRAY,
                modifier,
                messages::HINT_UNZEROED_NEEDS_AN_ARRAY,
            ));
        }
        self.refuse_retired_new_shared()?;
        let class_name = self.expect_identifier()?;
        let generic_args = self.maybe_parse_type_args()?;
        let args = self.parse_call_args()?;
        Ok(self.make_expr(
            ExpressionKind::New {
                class_name,
                args,
                generic_args,
            },
            start,
        ))
    }
}
