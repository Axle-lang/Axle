//! Token-stream navigation: `peek`, `advance`, `check`, `match_token`,
//! `expect`, span helpers, and type/variable-decl predicates.

use std::mem;

use axle_ast::expression::BinaryOp;
use axle_ast::Span;

use axle_lexer::token::kw;
use axle_lexer::{SpannedToken, Token};

use super::Parser;
use crate::error::ParseError;
use crate::expressions::WORD_OPERATORS;
use crate::messages;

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
            Token::StrictEqEq => Ok(BinaryOp::StrictEq),
            Token::StrictNotEq => Ok(BinaryOp::StrictNotEq),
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
            _ => Err(self.error(&messages::not_a_binary_operator(token))),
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
            // Past the end the Eof keeps the span of the last token, so a
            // diagnostic built from it still points into the file.
            SpannedToken {
                token: Token::Eof,
                span: self.end_span(),
            }
        }
    }

    /// Check if the current token matches the expected token without consuming.
    pub(crate) fn check(&self, expected: &Token) -> bool {
        mem::discriminant(&self.peek()) == mem::discriminant(expected)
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

    /// Consume a string that says one fixed text, and answer that text. A string
    /// with a `${…}` is an expression: where a text is asked for, it is not one.
    pub(crate) fn match_fixed_text(&mut self) -> Option<String> {
        let Token::StringLiteral(text) = self.peek() else {
            return None;
        };
        let fixed = text.plain()?.to_string();
        self.advance();
        Some(fixed)
    }

    /// Expect specific token or error.
    pub fn expect(&mut self, expected: Token) -> Result<SpannedToken, ParseError> {
        if self.check(&expected) {
            Ok(self.advance())
        } else {
            Err(ParseError::new(
                messages::expected_token(&expected, &self.peek()),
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
                    messages::expected_token(&Token::Greater, &other),
                    self.current_span(),
                ));
            }
        };
        // Rewrite the fused token to its remainder; `pos` stays put so the
        // enclosing generic level (or following operator) reads it next. Record the
        // original in the split-undo log first, so a turbofish speculation that
        // later fails can restore the glued token — else `a >> b` re-parses wrong.
        if self.pos < self.tokens.len() {
            self.token_splits
                .push((self.pos, self.tokens[self.pos].token.clone()));
            self.tokens[self.pos].token = remainder;
        }
        Ok(())
    }

    /// Expect the arm arrow of a `match` / `match type` / an impl-block arm
    /// table / lambda. The arm arrow is `=>`, the single canonical spelling.
    pub(crate) fn expect_arm_arrow(&mut self) -> Result<SpannedToken, ParseError> {
        if self.check(&Token::FatArrow) {
            Ok(self.advance())
        } else {
            Err(self.error(messages::ERR_EXPECTED_ARM_ARROW))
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
            // Certain keywords double as identifiers — spellings sourced from
            // `axle_lexer::token::kw` so the identifier-form string matches the
            // lexer's `#[token(...)]` exactly, one place to rename.
            Token::Ptr => {
                self.advance();
                Ok(kw::PTR.to_string())
            }
            Token::New => {
                self.advance();
                Ok(kw::NEW.to_string())
            }
            Token::SelfKw => {
                self.advance();
                Ok(kw::SELF.to_string())
            }
            _ => Err(ParseError::new(
                messages::expected_identifier(&self.peek()),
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
                messages::expected_named_identifier(expected, &Token::Identifier(name.clone())),
                self.current_span(),
            )),
            _ => Err(ParseError::new(
                messages::expected_named_identifier(expected, &self.peek()),
                self.current_span(),
            )),
        }
    }

    // === Span helpers / position ===

    /// Current token span.
    pub fn current_span(&self) -> Span {
        if self.is_at_end() {
            self.end_span()
        } else {
            self.tokens[self.pos].span
        }
    }

    /// Previous token span.
    pub fn previous_span(&self) -> Span {
        if self.pos == 0 {
            // Nothing precedes the first token: its own span is the nearest
            // real location.
            self.tokens.first().map_or(Span::new(0, 0), |t| t.span)
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    /// The span of the last token, the Eof the lexer appends; an empty
    /// stream (which the lexer never produces) reads as the file start.
    fn end_span(&self) -> Span {
        self.tokens.last().map_or(Span::new(0, 0), |t| t.span)
    }

    /// Check if at end of tokens.
    pub fn is_at_end(&self) -> bool {
        self.peek() == Token::Eof
    }

    /// The cursor's index, which is what a speculation records to roll back to.
    #[cfg(test)]
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    // === Type / variable-decl predicates ===

    /// Check if current token can start a variable declaration.
    ///
    /// `let`, `var` and `const` are the three that *do*; the rest — a type
    /// token before an identifier, an identifier before an identifier or a
    /// `<` — are the retired spellings, recognised here so the
    /// declaration parser can refuse each by name. Leaving them out would send
    /// them to the expression path, where `x : i32 = 0;` fails on the colon and
    /// the diagnostic names a token the author never wrote by mistake.
    pub fn is_variable_decl_start(&self) -> bool {
        match self.peek() {
            Token::Let | Token::Var | Token::Const => true,
            ref t if Self::is_type_token(t) => matches!(self.peek_ahead(1), Token::Identifier(_)),
            // An ownership verb or `not` followed by a name is an expression
            // statement (`unshare s;`), and so is a word operator between two names.
            Token::Identifier(_) if self.at_ownership_verb_here() => false,
            Token::Identifier(word) if word == "not" => false,
            Token::Identifier(_) => match self.peek_ahead(1) {
                Token::Identifier(second)
                    if WORD_OPERATORS.iter().any(|(spelled, _)| *spelled == second) =>
                {
                    false
                }
                Token::Identifier(_) => true, // retired `Type Name`
                Token::Less => true,          // retired `Type<...> Name`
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
    /// enum's backing type is one of those: `enum Flag as u8` reported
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
    use axle_lexer::token::{primitive_ty, Token};

    use super::super::Parser as Cursor;

    /// Every primitive spelling the lexer knows is a type token here.
    ///
    /// The two are separate lists — `primitive_ty::ALL` is the lexer's set of
    /// spellings, `is_type_token` the parser's set of tokens — and nothing but
    /// this test holds them together. A spelling missing from the parser's
    /// list still parses wherever a type is *expected*, and disappears at
    /// every site that decides by lookahead whether a type is coming. A width
    /// known to `parse_base_type` and not to this list gives
    /// `enum Flag as u8` the diagnostic "expected an identifier, found `u8`"
    /// while `let x : u8` parses.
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
