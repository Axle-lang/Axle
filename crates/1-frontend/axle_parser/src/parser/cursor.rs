//! Token-stream navigation: `peek`, `advance`, `check`, `match_token`,
//! `expect`, span helpers, and type/variable-decl predicates.

use super::Parser;
use crate::error::ParseError;
use axle_ast::{BinaryOp, Span};
use axle_lexer::{SpannedToken, Token};

impl Parser {
    /// Convert token to binary operator with proper error handling (with span).
    ///
    /// Internal method called from expression parsing to ensure error
    /// spans are preserved when a token is unexpectedly used as a
    /// binary operator.
    pub fn token_to_binary_op_with_span(&self, token: &Token) -> Result<BinaryOp, ParseError> {
        match token {
            Token::Plus => Ok(BinaryOp::Add),
            Token::Minus => Ok(BinaryOp::Sub),
            Token::Star => Ok(BinaryOp::Mul),
            Token::Slash => Ok(BinaryOp::Div),
            Token::Percent => Ok(BinaryOp::Mod),
            Token::EqEq => Ok(BinaryOp::Eq),
            Token::NotEq => Ok(BinaryOp::NotEq),
            Token::Less => Ok(BinaryOp::Less),
            Token::LessEq => Ok(BinaryOp::LessEq),
            Token::Greater => Ok(BinaryOp::Greater),
            Token::GreaterEq => Ok(BinaryOp::GreaterEq),
            Token::And => Ok(BinaryOp::And),
            Token::Or => Ok(BinaryOp::Or),
            Token::Ampersand => Ok(BinaryOp::BitAnd),
            Token::Pipe => Ok(BinaryOp::BitOr),
            Token::Caret => Ok(BinaryOp::BitXor),
            Token::ShiftLeft => Ok(BinaryOp::ShiftLeft),
            Token::ShiftRight => Ok(BinaryOp::ShiftRight),
            Token::UShiftRight => Ok(BinaryOp::UShiftRight),
            Token::DotDot => Ok(BinaryOp::Range),
            Token::DotDotEq => Ok(BinaryOp::RangeInclusive),
            Token::QuestionQuestion => Ok(BinaryOp::NullCoalesce),
            _ => Err(self.error(&crate::messages::not_a_binary_operator(token))),
        }
    }

    // === Token Navigation ===

    /// Get the current token without consuming it.
    /// Returns `Token::Eof` if at end of input.
    pub(crate) fn peek(&self) -> Token {
        if self.pos >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[self.pos].token.clone()
        }
    }

    /// Lookahead at the token `offset` positions ahead.
    /// Returns `Token::Eof` if the offset runs past the end.
    pub(crate) fn peek_ahead(&self, offset: usize) -> Token {
        let idx = self.pos + offset;
        if idx >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[idx].token.clone()
        }
    }

    /// Consume and return current token.
    pub(crate) fn advance(&mut self) -> SpannedToken {
        if self.pos < self.tokens.len() {
            let token = self.tokens[self.pos].clone();
            self.pos += 1;
            token
        } else {
            // If we've exhausted the token stream, return synthetic EOF with dummy span.
            SpannedToken {
                token: Token::Eof,
                span: Span::dummy(),
            }
        }
    }

    /// Check if the current token matches the expected token without consuming.
    pub(crate) fn check(&self, expected: &Token) -> bool {
        std::mem::discriminant(&self.peek()) == std::mem::discriminant(expected)
    }

    /// Check if current token is any identifier (without consuming).
    pub(crate) fn check_identifier(&self) -> bool {
        matches!(self.peek(), Token::Identifier(_))
    }

    /// Match token and consume if matches.
    pub(crate) fn match_token(&mut self, expected: &Token) -> bool {
        if self.check(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    /// Expect specific token or error.
    pub fn expect(&mut self, expected: Token) -> Result<SpannedToken, ParseError> {
        if self.check(&expected) {
            Ok(self.advance())
        } else {
            Err(ParseError::new(
                crate::messages::expected_token(&expected, &self.peek()),
                self.current_span(),
            ))
        }
    }

    /// Consume the single `>` that closes a generic argument / parameter
    /// list, splitting a glued multi-`>` token in place.
    ///
    /// The lexer's longest-match DFA fuses consecutive closing `>`s — and a
    /// trailing `=` — into one token: a nested generic such as
    /// `ArrayList<Shared<Point>>` lexes the inner+outer close as a single
    /// `>>`, and `let v : Vec<i32>= …` lexes the close+assign as `>=`. This
    /// consumes one `>` and rewrites the current token to the remainder
    /// (`>>` → `>`, `>>>` → `>>`, `>=` → `=`, `>>=` → `>=`, `>>>=` → `>>=`)
    /// without advancing `pos`, so the enclosing level consumes the next
    /// `>` (or the bare operator the rest spells). A plain `>` is consumed
    /// outright. The remainder keeps the fused token's span — a real source
    /// span (CONV-024), pointing at the close region.
    pub(crate) fn expect_generic_close(&mut self) -> Result<(), ParseError> {
        let remainder = match self.peek() {
            Token::Greater => {
                self.advance();
                return Ok(());
            }
            Token::ShiftRight => Token::Greater,
            Token::UShiftRight => Token::ShiftRight,
            Token::GreaterEq => Token::Assign,
            Token::ShrAssign => Token::GreaterEq,
            Token::UShrAssign => Token::ShrAssign,
            other => {
                return Err(ParseError::new(
                    crate::messages::expected_token(&Token::Greater, &other),
                    self.current_span(),
                ));
            }
        };
        // Rewrite the fused token to its remainder; `pos` stays put so the
        // enclosing generic level (or the following operator) reads it next.
        // Record the original in the split-undo log FIRST so a turbofish
        // speculation that later fails can restore the glued token (otherwise
        // `a >> b` / `a >= b` re-parses as the wrong tree — a silent misparse).
        if self.pos < self.tokens.len() {
            self.token_splits
                .push((self.pos, self.tokens[self.pos].token.clone()));
            self.tokens[self.pos].token = remainder;
        }
        Ok(())
    }

    /// Expect the arm arrow of a `match` / `match type` / trait `impl Self`
    /// table / lambda. The arm arrow is `=>`, the single canonical spelling.
    pub(crate) fn expect_arm_arrow(&mut self) -> Result<SpannedToken, ParseError> {
        if self.check(&Token::FatArrow) {
            Ok(self.advance())
        } else {
            Err(self.error(crate::messages::ERR_EXPECTED_ARM_ARROW))
        }
    }

    /// Expect identifier token.
    pub fn expect_identifier(&mut self) -> Result<String, ParseError> {
        match &self.peek() {
            Token::Identifier(name) => {
                let name = name.clone();
                self.advance();
                Ok(name)
            }
            // Allow certain keywords to be used as identifiers —
            // spellings sourced from `axle_lexer::token::kw` so the
            // identifier-form string matches the lexer's
            // `#[token(...)]` exactly (a future keyword rename
            // updates one place).
            Token::Shared => {
                self.advance();
                Ok(axle_lexer::token::kw::SHARED.to_string())
            }
            Token::Ptr => {
                self.advance();
                Ok(axle_lexer::token::kw::PTR.to_string())
            }
            Token::Volatile => {
                self.advance();
                Ok(axle_lexer::token::kw::VOLATILE.to_string())
            }
            Token::New => {
                self.advance();
                Ok(axle_lexer::token::kw::NEW.to_string())
            }
            Token::SelfKw => {
                self.advance();
                Ok(axle_lexer::token::kw::SELF.to_string())
            }
            _ => Err(ParseError::new(
                crate::messages::expected_identifier(&self.peek()),
                self.current_span(),
            )),
        }
    }

    /// Expect specific identifier value.
    pub fn expect_identifier_value(&mut self, expected: &str) -> Result<String, ParseError> {
        match &self.peek() {
            Token::Identifier(name) if name == expected => {
                let name = name.clone();
                self.advance();
                Ok(name)
            }
            Token::Identifier(name) => Err(ParseError::new(
                crate::messages::expected_named_identifier(
                    expected,
                    &Token::Identifier(name.clone()),
                ),
                self.current_span(),
            )),
            _ => Err(ParseError::new(
                crate::messages::expected_named_identifier(expected, &self.peek()),
                self.current_span(),
            )),
        }
    }

    // === Span helpers / position ===

    /// Current token span.
    pub fn current_span(&self) -> Span {
        if self.is_at_end() {
            self.tokens.last().map(|t| t.span).unwrap_or(Span::dummy())
        } else {
            self.tokens[self.pos].span
        }
    }

    /// Previous token span.
    pub fn previous_span(&self) -> Span {
        if self.pos == 0 {
            Span::dummy()
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    /// Check if at end of tokens.
    pub fn is_at_end(&self) -> bool {
        self.peek() == Token::Eof
    }

    /// Get current position (used by `with_speculation` for rollback).
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// Get token at position.
    pub(crate) fn token_at(&self, pos: usize) -> Token {
        if pos >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[pos].token.clone()
        }
    }

    /// Get token count.
    pub(crate) fn token_count(&self) -> usize {
        self.tokens.len()
    }

    // === Type / variable-decl predicates ===

    /// Check if current token can start a variable declaration.
    ///
    /// Rule: `let`/`const`/`shared`/`volatile` keyword, OR a type
    /// token followed by identifier, OR an identifier followed by an
    /// identifier / `<` (generic type, e.g. `ArrayList<T> xs`).
    pub fn is_variable_decl_start(&self) -> bool {
        match self.peek() {
            Token::Let | Token::Const | Token::Shared | Token::Volatile => true,
            ref t if Self::is_type_token(t) => matches!(self.peek_ahead(1), Token::Identifier(_)),
            Token::Identifier(_) => match self.peek_ahead(1) {
                Token::Identifier(_) => true, // `Type Name`
                Token::Less => true,          // `Type<...> Name` (generic)
                _ => false,
            },
            Token::Ptr => true, // `ptr<T> name`
            _ => false,
        }
    }

    /// Check if token is a primitive type keyword or type wrapper.
    ///
    /// Includes: primitives (i8..i64, u8..u64, f32, f64, bool, char,
    /// string, void) and Ptr (pointer wrapper).
    ///
    /// INVARIANT: this list must match all primitive-type arms in
    /// `types.rs::parse_base_type`. It is a list and not a derivation, so
    /// nothing but that sentence keeps the two together — a type missing here
    /// still *parses* wherever a type is expected outright, and is invisible
    /// at every site that decides by lookahead whether a type is coming. An
    /// enum's backing type is one of those: `enum Flag : u8` reported
    /// "expected an identifier, found `u8`".
    /// `test_is_type_token_covers_every_primitive_spelling` holds it.
    pub fn is_type_token(t: &Token) -> bool {
        matches!(
            t,
            Token::TypeI8
                | Token::TypeI16
                | Token::TypeI32
                | Token::TypeI64
                | Token::TypeU8
                | Token::TypeU16
                | Token::TypeU32
                | Token::TypeU64
                | Token::TypeF32
                | Token::TypeF64
                | Token::TypeBoolean
                | Token::TypeChar
                | Token::TypeString
                | Token::Void
                | Token::Ptr
        )
    }

    /// Check if the token at `offset` positions ahead is a type token.
    pub fn is_type_token_at(&self, offset: usize) -> bool {
        Self::is_type_token(&self.peek_ahead(offset))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Parser as Cursor;
    use axle_lexer::token::{primitive_ty, Token};

    /// Every primitive spelling the lexer knows is a type token here.
    ///
    /// The two are separate lists — `primitive_ty::ALL` is the lexer's set of
    /// spellings, `is_type_token` the parser's set of tokens — and nothing but
    /// this test holds them together. A spelling missing from the parser's
    /// list still parses wherever a type is *expected*, and disappears at
    /// every site that decides by lookahead whether a type is coming: the four
    /// unsigned widths were added to `parse_base_type` and not here, so
    /// `enum Flag : u8` reported "expected an identifier, found `u8`" while
    /// `let x : u8` was fine.
    #[test]
    fn test_is_type_token_covers_every_primitive_spelling() {
        for spelling in primitive_ty::ALL {
            // Through the lexer rather than a hand-written token, so the test
            // reads the same path a source file does.
            let toks = axle_lexer::tokenize(spelling)
                .unwrap_or_else(|e| panic!("`{spelling}` lexes: {e:?}"));
            let tok = &toks
                .first()
                .unwrap_or_else(|| panic!("`{spelling}` lexes to at least one token"))
                .token;
            assert!(
                Cursor::is_type_token(tok),
                "`{spelling}` lexes as a primitive type but the parser does not \
                 recognise it in type position"
            );
        }
    }

    /// And nothing else is. A list that answered `true` too widely would let a
    /// keyword open a type position and turn a mistyped program into a
    /// confusing parse rather than a clear one.
    #[test]
    fn test_is_type_token_rejects_a_non_type_keyword() {
        for tok in [Token::Let, Token::Fn, Token::If, Token::Return] {
            assert!(!Cursor::is_type_token(&tok), "{tok:?} is not a type");
        }
    }
}
