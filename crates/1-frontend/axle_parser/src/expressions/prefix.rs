//! Prefix-side expression parsing: `parse_prefix` dispatcher plus the
//! atoms it delegates to (literal, identifier, unary, await, async
//! block, struct init, array literal).

use axle_ast::{Expression, ExpressionKind, Span, UnaryOp};

use axle_lexer::Token;

use super::ownership_verb::OwnershipVerb;
use super::PREFIX_BINDING_POWER;
use crate::error::ParseError;
use crate::messages;
use crate::parser::{Parser, Speculation};

impl Parser {
    pub fn parse_prefix(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        match self.peek().clone() {
            // Literals
            Token::IntLiteral(v) => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::IntLiteral(v), start))
            }
            Token::FloatLiteral(v) => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::FloatLiteral(v), start))
            }
            Token::StringLiteral(s) => {
                self.advance();
                self.parse_string_or_interpolation(s, start)
            }
            Token::CharLiteral(c) => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::CharLiteral(c), start))
            }
            Token::True => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::BoolLiteral(true), start))
            }
            Token::False => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::BoolLiteral(false), start))
            }
            Token::Null => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::NullLiteral, start))
            }
            Token::SelfKw => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::SelfExpr, start))
            }

            // `own a`, `mut a`: reserved for the parameter prefix, so in an
            // expression each word can only be the grant a call site writes.
            Token::Own => self.parse_ownership_verb(OwnershipVerb::Own, start),
            Token::Mut => self.parse_ownership_verb(OwnershipVerb::Mut, start),

            // `share x`, `unshare s`, `downgrade s`, `upgrade w`, `copy a`: words
            // only where an operand follows, so the same spellings stay ordinary
            // names.
            Token::Identifier(name) if self.at_ownership_verb(&name).is_some() => {
                match self.at_ownership_verb(&name) {
                    Some(verb) => self.parse_ownership_verb(verb, start),
                    None => self.parse_identifier_expr(),
                }
            }

            // `not x` is Python; two names side by side are never an expression, so
            // the word can be told from a function called `not`.
            Token::Identifier(name)
                if name == "not" && matches!(self.peek_ahead(1), Token::Identifier(_)) =>
            {
                Err(self.error_hint(
                    &messages::word_operator("not", "!"),
                    messages::HINT_WORD_OPERATOR,
                ))
            }
            Token::Identifier(_) => self.parse_identifier_expr(),

            // `ptr` is also a legal identifier in expression position (a field
            // or a local named `ptr`).
            Token::Ptr => {
                let name = "ptr";
                self.advance();
                Ok(self.make_expr(ExpressionKind::Identifier(name.to_string()), start))
            }

            // Parenthesis or tuple or lambda
            Token::LParen => self.parse_paren_or_tuple_or_lambda(),

            // Array literal
            Token::LBracket => self.parse_array_literal(),

            // Prefix unary
            Token::Minus => self.parse_unary(UnaryOp::Negate, start),
            Token::Not => self.parse_unary(UnaryOp::LogicalNot, start),
            Token::Tilde => self.parse_unary(UnaryOp::BitNot, start),

            // Dereference
            Token::Star => {
                self.advance();
                let e = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
                Ok(self.make_expr(ExpressionKind::Dereference(Box::new(e)), start))
            }

            // Address of
            Token::Ampersand => {
                self.advance();
                let e = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
                Ok(self.make_expr(ExpressionKind::AddressOf(Box::new(e)), start))
            }

            // Pre-increment/decrement
            Token::PlusPlus => {
                self.advance();
                let e = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
                Ok(self.make_expr(ExpressionKind::PreIncrement(Box::new(e)), start))
            }
            Token::MinusMinus => {
                self.advance();
                let e = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
                Ok(self.make_expr(ExpressionKind::PreDecrement(Box::new(e)), start))
            }

            // Spread in a non-element position: `parse_array_element` consumes a
            // literal's `...` before this runs, so reaching here means it is
            // misplaced (`let x = ...a;`). Parse it as an `ExpressionKind::Spread`
            // anyway and let sema reject it with a pointed E0735.
            Token::DotDotDot => {
                self.advance();
                let e = self.parse_expression()?;
                Ok(self.make_expr(ExpressionKind::Spread(Box::new(e)), start))
            }

            // Spawn
            Token::Spawn => {
                self.advance();
                let e = self.parse_expression()?;
                Ok(self.make_expr(ExpressionKind::Spawn(Box::new(e)), start))
            }

            // Layout measurements
            Token::SizeOf => self.parse_sizeof(),
            Token::OffsetOf => self.parse_offsetof(),

            // New
            Token::New => self.parse_new(),

            // Match expression
            Token::Match => self.parse_match_expr(),

            // Await expression
            Token::Await => self.parse_await_expr(start),

            // Async block expression: async { ... }
            Token::Async => self.parse_async_block_expr(start),

            // Typed array constructor: `T[count]` (zero-init) or
            // `T[count](value)`. Type keywords appear in expression
            // position only here.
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
                if matches!(self.peek_ahead(1), Token::LBracket) =>
            {
                self.parse_typed_array_constructor(start)
            }
            _ => Err(self.error(&messages::unexpected_in_expression(&self.peek()))),
        }
    }

    /// Parse `await expr` — block until the handle resolves. Also recognises
    /// the `await all <expr>` sugar (join every handle in `<expr>`): `all` is a
    /// **contextual** keyword, never reserved, recognised only right after
    /// `await` when it is itself followed by a token that can start an
    /// expression.
    ///
    /// The one theoretical collision — a handle variable literally named `all`,
    /// written as `await all` with nothing after — falls through to the
    /// plain-await arm below, since `all` is then not followed by an
    /// expression.
    pub(super) fn parse_await_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance(); // consume 'await'
        if self.is_contextual_all() {
            self.advance(); // consume 'all'
            let futures = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
            let span = start.merge(self.previous_span());
            return Ok(self.make_expr(ExpressionKind::AwaitAll(futures), span));
        }
        let future = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::Await(future), span))
    }

    /// `true` when the parser sits at the contextual `all` keyword: an
    /// `Identifier("all")` immediately followed by a token that can start
    /// an expression. A terminator right after (`;`, `)`, `}`, `]`, `,`,
    /// EOF) means `all` is standing alone as a plain identifier operand.
    fn is_contextual_all(&self) -> bool {
        matches!(self.peek(), Token::Identifier(name) if name == "all")
            && !matches!(
                self.peek_ahead(1),
                Token::Semicolon
                    | Token::RParen
                    | Token::RBrace
                    | Token::RBracket
                    | Token::Comma
                    | Token::Eof
            )
    }

    /// Parse `async { block }` — an asynchronous block expression.
    pub(super) fn parse_async_block_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance(); // consume 'async'
        if !self.check(&Token::LBrace) {
            return Err(self.error(messages::ERR_EXPECTED_LBRACE_AFTER_ASYNC));
        }
        let block = self.parse_block()?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::AsyncBlock(block), span))
    }

    /// Parse identifier expression (variable, function call, struct init)
    pub(super) fn parse_identifier_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let name = self.expect_identifier()?;

        // `Box<i32>::kindName` — a path whose head names an instantiation.
        // Only an instantiation has bodies, so this is the only writable form
        // of a static on a generic class.
        //
        // Speculated because `<` is ambiguous with a comparison: `a < b :: c` is
        // not a path, and the speculation rolls the cursor back when the `::` does
        // not arrive. Requiring `::` is what makes the ambiguity decidable — a
        // type-argument list here only when a path follows it.
        if self.check(&Token::Less) {
            match self.with_speculation(|p| p.try_parse_generic_path(&name, start)) {
                Speculation::Fit(path) => return Ok(path),
                Speculation::Refused(e) => return Err(e),
                Speculation::NoFit => {}
            }
        }

        // Struct init: `User { name: "Alice", age: 25 }`. A `{` here is a
        // literal everywhere except a head position, where it opens the
        // construct's body instead — see `Parser::brace_opens_block`.
        if self.check(&Token::LBrace) && !self.brace_opens_block {
            return self.parse_struct_init(name, start);
        }

        // Just an identifier
        Ok(self.make_expr(ExpressionKind::Identifier(name), start))
    }

    /// `Name<A, B>::leaf` — the head of a path, given type arguments.
    ///
    /// Errors (rolling the speculation back) unless the `<…>` parses as a
    /// type-argument list **and** is followed by `::`. Both halves are
    /// required: without the first a comparison would be eaten, without the
    /// second `a < b` followed by anything else would be.
    ///
    /// Only the head takes arguments. A later link is an ordinary
    /// `ScopedPath` built by the postfix parser, which leaves the list empty.
    fn try_parse_generic_path(
        &mut self,
        name: &str,
        start: Span,
    ) -> Result<Expression, ParseError> {
        let generic_args = self.maybe_parse_type_args()?;
        if generic_args.is_empty() {
            return Err(self.error(messages::ERR_UNEXPECTED_POSTFIX));
        }
        self.expect(Token::ColonColon)?;
        let leaf = self.expect_identifier()?;
        let namespace = self.make_expr(ExpressionKind::Identifier(name.to_string()), start);
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::ScopedPath {
                namespace: Box::new(namespace),
                name: leaf,
                generic_args,
            },
            span,
        ))
    }

    /// Parse array literal: `[a, b, c]` (list of elements). An element may
    /// be a `...expr` spread (`[a, ...arr, b]`), which is wrapped in
    /// [`ExpressionKind::Spread`] — sema splices its array source's
    /// elements into the result.
    ///
    /// Bulk initialisers use the typed constructor `T[count]` (or
    /// `T[count](value)`) — see [`Self::parse_typed_array_constructor`].
    pub(super) fn parse_array_literal(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::LBracket)?;
        let mut elements = vec![];

        while !self.check(&Token::RBracket) {
            elements.push(self.parse_array_element()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        self.expect(Token::RBracket)?;
        Ok(self.make_expr(ExpressionKind::ArrayInit(elements), start))
    }

    /// Parse one array-literal element: either a `...expr` spread element
    /// or a plain expression. A leading `...` consumes the token and wraps
    /// the following expression in [`ExpressionKind::Spread`]; sema rejects
    /// a spread that reaches any other position (E0735).
    fn parse_array_element(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        if self.match_token(&Token::DotDotDot) {
            let inner = self.parse_expression()?;
            return Ok(self.make_expr(ExpressionKind::Spread(Box::new(inner)), start));
        }
        self.parse_expression()
    }

    /// `true` when `name` is an ownership verb used as one: spelled `share`,
    /// `unshare`, `downgrade`, `upgrade` or `copy` and followed directly by the
    /// start of an operand (a name, `new`, `self` or `ptr`).
    ///
    /// Two adjacent operand starts with no operator between them are not an
    /// expression in any other reading, so this takes no valid program from a
    /// name that merely looks like a verb: `upgrade(x)`, `upgrade.n`, `upgrade[0]`,
    /// `upgrade + 1` and a bare `upgrade` all keep their ordinary meaning.
    fn at_ownership_verb(&self, name: &str) -> Option<OwnershipVerb> {
        let verb = OwnershipVerb::from_word(name)?;
        matches!(
            self.peek_ahead(1),
            Token::Identifier(_) | Token::New | Token::SelfKw | Token::Ptr
        )
        .then_some(verb)
    }

    /// Whether the cursor is on an ownership verb with its operand after it, which
    /// is a statement that starts with an expression and not with a declaration.
    pub(crate) fn at_ownership_verb_here(&self) -> bool {
        matches!(self.peek(), Token::Identifier(name) if self.at_ownership_verb(&name).is_some())
    }

    /// Parse an ownership verb and its operand. The operand binds like a unary
    /// operator's: postfix (`.`, `[]`, a call) is part of it, binary operators
    /// are not.
    fn parse_ownership_verb(
        &mut self,
        verb: OwnershipVerb,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let operand = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
        Ok(self.make_expr(verb.wrap(operand), start.merge(self.previous_span())))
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
            self.synth_type_default(&elem_token, start)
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
    fn synth_type_default(&mut self, ty_token: &Token, span: Span) -> Expression {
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
            _ => ExpressionKind::IntLiteral(0),
        };
        // Mint a fresh id via `make_expr` — never a literal `NodeId::new(0)`,
        // which collides with the first parsed node and with every other
        // synthesized fill (the fresh-id-per-node invariant `make_expr` upholds).
        self.make_expr(kind, span)
    }

    /// Parse unary operation
    pub(super) fn parse_unary(
        &mut self,
        op: UnaryOp,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let e = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
        Ok(self.make_expr(
            ExpressionKind::Unary {
                op,
                operand: Box::new(e),
            },
            start,
        ))
    }
}
