//! The parenthesised type forms — `(A, B)`, `(A, B) => R` and the grouping `(A)`.
//!
//! One opening `(` in type position starts any of them, and only what follows
//! the closing `)` says which: a `=>` makes the list a function type's
//! parameters, a lone unnamed element with no trailing comma is that element
//! (`(T | null)[]` is an array of nullable elements), anything else makes it a
//! tuple. So they are parsed together, once, rather than guessed at and
//! backtracked over. A one-element tuple keeps its comma: `(A,)`.
//!
//! A tuple element may carry a name — `(w: i32, h: i32)`. It is a **reading
//! aid over a position**, not part of the type: `(w: i32, h: i32)` and
//! `(i32, i32)` are the same type, and what the name buys is `size.w` beside
//! `size.0`. The rule itself lives on `axle_hir_core::ty::TupleShape`, which is what
//! every assignability check reads.

use axle_ast::types::AxleType;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    /// Parse a type that begins with `(`, having not yet consumed it.
    pub(crate) fn parse_paren_type(&mut self) -> Result<AxleType, ParseError> {
        self.advance();
        let mut types = Vec::new();
        let mut labels = Vec::new();
        let mut separated = false;
        if !self.check(&Token::RParen) {
            self.parse_tuple_element(&mut types, &mut labels)?;
            while self.match_token(&Token::Comma) {
                separated = true;
                // `(i32, f64,)` — a trailing comma, as everywhere else a
                // list is written.
                if self.check(&Token::RParen) {
                    break;
                }
                self.parse_tuple_element(&mut types, &mut labels)?;
            }
        }
        self.expect(Token::RParen)?;

        if self.match_token(&Token::FatArrow) {
            // `(w: i32) => i32` — a function type is called, not accessed,
            // so a name here would have nowhere to be read. Refused rather
            // than dropped: a name that silently does nothing is worse than
            // one refused at the place it was written.
            if labels.iter().any(Option::is_some) {
                return Err(ParseError::new(
                    "a function type's parameters cannot be named here — a name \
                     belongs on the declaration (`fn f(w : i32)`), which is \
                     where it can be referred to",
                    self.previous_span(),
                ));
            }
            let return_type = self.parse_type()?;
            return Ok(AxleType::Function {
                params: types,
                return_type: Box::new(return_type),
                is_async: false,
                is_variadic: false,
                abi: None,
            });
        }
        let grouping = types.len() == 1 && !separated && labels.iter().all(Option::is_none);
        if grouping {
            if let Some(inner) = types.pop() {
                return Ok(inner);
            }
        }
        Ok(AxleType::Tuple(types, labels))
    }

    /// One element of a parenthesised type list: `T`, or `name : T`.
    ///
    /// Both lists are always pushed to, so `labels[i]` describes `types[i]`
    /// whether or not that position was named — a parallel list with holes
    /// rather than a map, because the position is the identity and the name
    /// is the aid.
    ///
    /// Two tokens settle whether a name was written, with nothing to
    /// backtrack over: a type never begins with an identifier followed by
    /// `:`, since a qualified path spells its separator as the single `::`
    /// token.
    fn parse_tuple_element(
        &mut self,
        types: &mut Vec<AxleType>,
        labels: &mut Vec<Option<String>>,
    ) -> Result<(), ParseError> {
        let label = if matches!(self.peek(), Token::Identifier(_))
            && matches!(self.peek_ahead(1), Token::Colon)
        {
            let name = self.expect_identifier()?;
            self.expect(Token::Colon)?;
            Some(name)
        } else {
            None
        };
        types.push(self.parse_type()?);
        labels.push(label);
        Ok(())
    }
}
