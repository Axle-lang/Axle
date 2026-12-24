//! Statement parsing — control flow, loops, exception handling, and
//! variable declarations.
//!
//! The central `parse_statement` dispatcher delegates to thematic
//! submodules:
//! - [`if_stmt`] — `if` / `else`
//! - [`loops`] — `for`, `while`, `do-while`, `for-of`
//! - [`foreign`] — statement keywords of another language, refused where they begin
//! - [`match_stmt`] — `match` as a statement
//! - [`throw_try`] — `throw`, `try-catch`, `try-with-resources`
//! - [`jumps`] — `return`, `defer`, `unset`, `drop`, `synchronized`
//! - [`variables`] — variable declarations

pub(crate) mod variables;

mod foreign;
mod if_stmt;
mod jumps;
mod loops;
mod match_stmt;
mod throw_try;

#[cfg(test)]
mod foreign_tests;
#[cfg(test)]
mod tests;

use axle_ast::statement::{Block, Statement, StatementKind};
use axle_ast::VectorizeHint;

use axle_lexer::Token;

use crate::error::{ParseError, Recovery};
use crate::messages;
use crate::parser::{Nesting, Parser};

use self::variables::VarDeclSite;

impl Parser {
    /// Parse statement - dispatcher. The entry bounds how deep statements nest
    /// ([`with_depth`]): every block, loop body and `defer` chain re-enters here.
    pub fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        self.with_depth(Nesting::Statement, |p| p.parse_statement_inner())
    }

    fn parse_statement_inner(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();

        if let Some(refusal) = self.refuse_foreign_statement() {
            return Err(refusal);
        }

        match self.peek() {
            Token::LBrace => {
                let block = self.parse_block()?;
                Ok(self.make_stmt(
                    StatementKind::Block(Box::new(block)),
                    start.merge(self.previous_span()),
                ))
            }
            // `unsafe { ... }` — a marked block. The marker stays on the AST (not
            // collapsed to a plain block) so sema can gate raw-pointer operations
            // (deref of `ptr<T>`, `i64 ↔ ptr` casts) to this region.
            Token::Unsafe => {
                self.advance();
                let block = self.parse_block()?;
                Ok(self.make_stmt(
                    StatementKind::Unsafe(Box::new(block)),
                    start.merge(self.previous_span()),
                ))
            }
            Token::If => self.parse_if(),
            Token::For => self.parse_for_or_foreach(None),
            Token::While => self.parse_while(None),
            Token::Do => self.parse_do_while(None),
            Token::At => self.parse_annotated_loop_statement(),
            Token::Match => self.parse_match(),
            Token::Break => {
                self.advance();
                self.expect_semicolon_recovering();
                Ok(self.make_stmt(StatementKind::Break, start.merge(self.previous_span())))
            }
            Token::Continue => {
                self.advance();
                self.expect_semicolon_recovering();
                Ok(self.make_stmt(StatementKind::Continue, start.merge(self.previous_span())))
            }
            Token::Return => self.parse_return(),
            Token::Defer => self.parse_defer(),
            Token::Throw => self.parse_throw(),
            Token::Try => self.parse_try(),
            Token::Synchronized => self.parse_synchronized(),
            Token::Drop => self.parse_drop(),
            Token::Super => {
                self.advance();
                let args = self.parse_call_args()?;
                self.expect_semicolon_recovering();
                Ok(self.make_stmt(
                    StatementKind::SuperCall { args },
                    start.merge(self.previous_span()),
                ))
            }
            _ if self.at_destructuring_binding() => {
                let decl = self.parse_destructuring_decl()?;
                Ok(self.make_stmt(
                    StatementKind::Destructure(decl),
                    start.merge(self.previous_span()),
                ))
            }
            // `const` is a file-scope spelling, and this is a body: named here
            // rather than left to the declaration parser, so the message says
            // which of the two the author reached for.
            Token::Const => Err(self.error_hint(
                messages::ERR_CONST_LOCAL_IS_LET,
                messages::HINT_CONST_LOCAL_IS_LET,
            )),
            _ if self.is_variable_decl_start() => {
                let decl = self.parse_variable_decl(VarDeclSite::Binding)?;
                Ok(self.make_stmt(
                    StatementKind::VariableDecl(decl),
                    start.merge(self.previous_span()),
                ))
            }
            Token::Fn
            | Token::Class
            | Token::Struct
            | Token::Trait
            | Token::Enum
            | Token::TypeAlias => {
                let decl = self.parse_declaration()?;
                Ok(self.make_stmt(
                    StatementKind::Declaration(decl),
                    start.merge(self.previous_span()),
                ))
            }
            _ => {
                let expr = self.parse_expression()?;
                self.expect_semicolon_recovering();
                Ok(self.make_stmt(
                    StatementKind::Expression(expr),
                    start.merge(self.previous_span()),
                ))
            }
        }
    }

    /// Parse a `@vectorize` / `@vectorize(disable)` /
    /// `@vectorize(width: N)` / `@unroll(N)` annotation followed by a
    /// `for` / `while` / `do-while` loop. Other annotation targets
    /// aren't valid (statement-level decorators only apply to loops
    /// today) — they surface as `ParseError` rather than silently
    /// producing an un-annotated statement.
    fn parse_annotated_loop_statement(&mut self) -> Result<Statement, ParseError> {
        let hint = self.parse_loop_annotation()?;
        match self.peek() {
            Token::For => self.parse_for_or_foreach(Some(hint)),
            Token::While => self.parse_while(Some(hint)),
            Token::Do => self.parse_do_while(Some(hint)),
            _ => Err(self.error(messages::ERR_VECTORIZE_NOT_BEFORE_LOOP)),
        }
    }

    /// Parse one of the recognised loop annotations and return the
    /// matching hint. Caller positions on the `@` token.
    ///
    /// Recognises:
    /// * `@vectorize`                 → [`VectorizeHint::Enable`]
    /// * `@vectorize(disable)`        → [`VectorizeHint::Disable`]
    /// * `@vectorize(width: <int>)`   → [`VectorizeHint::Width`]
    /// * `@unroll(<int>)`             → [`VectorizeHint::Unroll`]
    fn parse_loop_annotation(&mut self) -> Result<VectorizeHint, ParseError> {
        self.expect(Token::At)?;
        let name = match self.peek() {
            Token::Identifier(s) => s.clone(),
            _ => {
                return Err(self.error(messages::ERR_ANNOTATION_NAME_EXPECTED));
            }
        };
        self.advance(); // consume identifier
        match name.as_str() {
            "vectorize" => self.parse_vectorize_args(),
            "unroll" => self.parse_unroll_args(),
            _ => Err(self.error(
                "unknown loop annotation; supported: `@vectorize`, `@vectorize(disable)`, \
                 `@vectorize(width: N)`, `@unroll(N)`",
            )),
        }
    }

    /// `@vectorize` keyword already consumed — finish the optional
    /// `(disable)` / `(width: N)` argument list. Bare `@vectorize`
    /// resolves to [`VectorizeHint::Enable`].
    fn parse_vectorize_args(&mut self) -> Result<VectorizeHint, ParseError> {
        if !self.match_token(&Token::LParen) {
            return Ok(VectorizeHint::Enable);
        }
        // First identifier inside the parens decides the form.
        let arg_name = match self.peek() {
            Token::Identifier(s) => s.clone(),
            _ => {
                return Err(self.error(
                    "expected `disable` or `width:` inside `@vectorize(...)` argument list",
                ));
            }
        };
        self.advance();
        let hint = match arg_name.as_str() {
            "disable" => VectorizeHint::Disable,
            "width" => {
                self.expect(Token::Colon)?;
                let n = self.expect_positive_int_literal(
                    "expected a positive integer after `@vectorize(width:`",
                )?;
                VectorizeHint::Width(n)
            }
            _ => {
                return Err(self.error(messages::ERR_VECTORIZE_UNKNOWN_ARGUMENT));
            }
        };
        self.expect(Token::RParen)?;
        Ok(hint)
    }

    /// `@unroll` keyword already consumed — parse `(N)`. `N == 0` is
    /// rejected so the user doesn't accidentally request "fully
    /// unroll" through a typo; LLVM accepts 0 as unbounded, so the
    /// parser is the only place that refuses it.
    fn parse_unroll_args(&mut self) -> Result<VectorizeHint, ParseError> {
        self.expect(Token::LParen)?;
        let n =
            self.expect_positive_int_literal("expected a positive integer inside `@unroll(...)`")?;
        self.expect(Token::RParen)?;
        Ok(VectorizeHint::Unroll(n))
    }

    /// Helper — consume a single `Token::IntLiteral` and assert it
    /// fits in `u32` and is non-zero. Used for the `width:` and
    /// `@unroll(...)` arguments.
    fn expect_positive_int_literal(&mut self, msg: &str) -> Result<u32, ParseError> {
        let v = match self.peek() {
            &Token::IntLiteral(v) => v,
            _ => return Err(self.error(msg)),
        };
        let literal_span = self.current_span();
        self.advance();
        if v <= 0 || v > u32::MAX as i128 {
            return Err(self.error_at(msg, literal_span));
        }
        Ok(v as u32)
    }

    /// Parse block `{ statements }`.
    pub fn parse_block(&mut self) -> Result<Block, ParseError> {
        let start = self.current_span();
        self.expect(Token::LBrace)?;

        let mut statements = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Mirror `parse_program`'s catch loop, but resync *within*
            // the block: a malformed statement is recorded and skipped,
            // and the following statements keep parsing instead of being
            // dropped with the propagated error.
            let statement_start = self.pos;
            let splits_at_start = self.token_splits.len();
            match self.parse_statement() {
                Ok(stmt) => statements.push(stmt),
                Err(e) => {
                    let recovery = e.recovery;
                    self.add_error(e);
                    match recovery {
                        Recovery::Resync => self.synchronize_in_block(statement_start),
                        Recovery::DiscardStatement => {
                            self.discard_statement_from(statement_start, splits_at_start)
                        }
                        Recovery::AlreadyConsumed => {}
                    }
                }
            }
        }

        self.expect(Token::RBrace)?;
        Ok(Block::new(statements, start.merge(self.previous_span())))
    }
}
