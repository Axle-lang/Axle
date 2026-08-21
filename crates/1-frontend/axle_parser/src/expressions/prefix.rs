//! Prefix-side expression parsing: `parse_prefix` dispatcher plus the
//! atoms it delegates to (literal, identifier, unary, await, async
//! block, struct init, array literal).

use super::PREFIX_BINDING_POWER;
use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{Expression, ExpressionKind, FieldInit, Span, UnaryOp};
use axle_lexer::Token;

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
            Token::Identifier(_) => self.parse_identifier_expr(),
            // Memory-qualifier keywords are also legal identifiers in
            // expression position (e.g. fields named `ptr`, `shared`).
            Token::Ptr | Token::Shared | Token::Volatile => {
                let name =
                    match self.peek() {
                        Token::Ptr => "ptr",
                        Token::Shared => "shared",
                        Token::Volatile => "volatile",
                        // The enclosing arm only matches these three keyword
                        // tokens; any other token here is an internal parser
                        // desync, surfaced as an error rather than a panic.
                        _ => return Err(ParseError::new(
                            "internal: memory-qualifier keyword expected in expression position",
                            start,
                        )),
                    };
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
            // Spread in a non-element position. Inside an array literal the
            // `...` is consumed by `parse_array_element` before this runs, so
            // reaching here means the spread is misplaced (`let x = ...a;`).
            // Parse it as an `ExpressionKind::Spread` anyway and let sema
            // reject it with a pointed E0735, rather than a bare "unexpected
            // token" parse error.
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
            // Malloc
            Token::Malloc => self.parse_malloc(),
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
            _ => Err(self.error(&crate::messages::unexpected_in_expression(&self.peek()))),
        }
    }

    /// Parse `await expr` — block until the future resolves. Also
    /// recognises the `await all <expr>` sugar (join every future in
    /// `<expr>`): `all` is a
    /// **contextual** keyword, never reserved, recognised only right after
    /// `await` when it is itself followed by a token that can start an
    /// expression. The one theoretical collision — a bare `Future`
    /// variable literally named `all`, written as `await all` with
    /// nothing after — falls through to the plain-await arm below, since
    /// `all` is then not followed by an expression.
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
            return Err(self.error(crate::messages::ERR_EXPECTED_LBRACE_AFTER_ASYNC));
        }
        let block = self.parse_block()?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::AsyncBlock(block), span))
    }

    /// Parse identifier expression (variable, function call, struct init)
    pub(super) fn parse_identifier_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let name = self.expect_identifier()?;

        // Struct init: User { name: "Alice", age: 25 }
        if self.check(&Token::LBrace) && self.is_struct_init_lookahead() {
            return self.parse_struct_init(name, start);
        }

        // Just an identifier
        Ok(self.make_expr(ExpressionKind::Identifier(name), start))
    }

    /// Lookahead to distinguish a struct initialiser (`User { x: 1 }`)
    /// from an identifier that merely precedes a brace block — most
    /// importantly a `match` scrutinee (`match rl { 1 => … }`), where
    /// `rl` must stay a bare identifier and the `{` opens the arm list.
    ///
    /// The scan is bounded to the candidate `{…}` opened at the cursor:
    /// a `field:` colon at brace depth 1 before that brace closes marks
    /// a struct initialiser; a depth-1 `;` (a block statement) or the
    /// matching `}` closing with no such colon marks a plain block. The
    /// scan must NOT run past the matching brace — tokens after it
    /// belong to following statements (e.g. a later `let x : T`), and
    /// counting their colons would misread a block as a struct init.
    pub(super) fn is_struct_init_lookahead(&self) -> bool {
        let mut depth = 0;
        let mut i = self.pos();
        while i < self.token_count() {
            match self.token_at(i) {
                Token::LBrace => depth += 1,
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        // No `field:` colon anywhere inside. The braces may
                        // still be a literal written entirely in shorthand
                        // (`Vec3 { x, y, z }`), which carries no colon at all.
                        return self.is_field_shorthand_lookahead();
                    }
                }
                Token::Colon if depth == 1 => return true,
                Token::Semicolon if depth == 1 => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    /// Lookahead for an **all-shorthand** literal — `Vec3 { x, y, z }`, where
    /// every field takes its value from a binding of the same name and no
    /// colon is written.
    ///
    /// The recognised shape is deliberately the narrowest one that can mean
    /// nothing else: at least one field, and every token inside the braces is
    /// an identifier or a comma. That is what keeps a paren-less block body
    /// (`if ready { … }`, `while flag { … }`) out of it — a statement carries
    /// a `;`, a call carries parentheses, a match arm carries `=>`, and each
    /// of those is a token this scan refuses. A mixed literal
    /// (`P { x, y: 2 }`) is not this shape; it is caught by the colon rule in
    /// [`Self::is_struct_init_lookahead`] before the scan is reached.
    fn is_field_shorthand_lookahead(&self) -> bool {
        let mut i = self.pos() + 1; // past the `{`
        let mut fields = 0;
        // Alternating: an identifier is expected, then a comma, then again.
        let mut expect_ident = true;
        while i < self.token_count() {
            match self.token_at(i) {
                // A trailing comma leaves `expect_ident` set, and that is
                // fine: the alternation already refuses `{ , x }` and
                // `{ x,, y }`, so a non-zero count means a well-formed list.
                Token::RBrace => return fields > 0,
                Token::Identifier(_) if expect_ident => {
                    fields += 1;
                    expect_ident = false;
                }
                Token::Comma if !expect_ident => expect_ident = true,
                _ => return false,
            }
            i += 1;
        }
        false
    }

    /// Parse struct initialization — `Name { field: value, … }`, where a
    /// field may be written in **shorthand**: `Name { x, y }` is `Name { x: x,
    /// y: y }`, taking each value from the binding of the same name.
    ///
    /// The shorthand expands here, into the same [`FieldInit`] the long form
    /// produces, so nothing downstream distinguishes the two: an unknown name
    /// is the field-not-found diagnostic it already was, and an undefined
    /// binding is the undefined-variable one.
    pub(super) fn parse_struct_init(
        &mut self,
        name: String,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.expect(Token::LBrace)?;
        let mut fields = vec![];

        while !self.check(&Token::RBrace) {
            let field_span = self.current_span();
            let field_name = self.expect_identifier()?;
            let value = if self.match_token(&Token::Colon) {
                self.parse_expression()?
            } else {
                self.make_expr(ExpressionKind::Identifier(field_name.clone()), field_span)
            };
            let span = self.current_span();
            fields.push(FieldInit {
                name: field_name,
                value,
                span,
            });
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        self.expect(Token::RBrace)?;
        Ok(self.make_expr(
            ExpressionKind::StructInit {
                name,
                name_span: start,
                fields,
            },
            start,
        ))
    }

    /// Parse array literal: `[a, b, c]` (list of elements). An element may
    /// be a `...expr` spread (`[a, ...arr, b]`), which is wrapped in
    /// [`ExpressionKind::Spread`] — sema splices its array source's
    /// elements into the result. Bulk initialisers use the typed
    /// constructor `T[count]` (or `T[count](value)`) — see
    /// `parse_typed_array_constructor`.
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
