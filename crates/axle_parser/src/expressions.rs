use crate::error::ParseError;
use crate::operator::{compound_to_binary_op, infix_binding_power, postfix_binding_power};
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{
    AxleType, Expression, ExpressionKind, FieldInit, LambdaBody, LambdaParam, Span, StringPart,
    UnaryOp,
};

// Binding power for unary prefix operators (*, &, ++, --)
const PREFIX_BINDING_POWER: u8 = 27;

impl Parser {
    /// Parse expression (entry point)
    pub fn parse_expression(&mut self) -> Result<Expression, ParseError> {
        self.parse_expression_bp(0)
    }

    /// Parse expression with binding power (Pratt parser — main loop)
    pub fn parse_expression_bp(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let mut left = self.parse_prefix()?;

        loop {
            let token = self.peek().clone();

            if let Some(bp) = postfix_binding_power(&token) {
                if bp < min_bp {
                    break;
                }
                left = self.parse_postfix(left)?;
                continue;
            }

            if let Some((l_bp, r_bp)) = infix_binding_power(&token) {
                if l_bp < min_bp {
                    break;
                }
                left = self.parse_infix(left, token, r_bp, start)?;
                continue;
            }

            break;
        }

        Ok(left)
    }

    /// Dispatch infix operator: routes to specific handler based on token kind.
    fn parse_infix(
        &mut self,
        left: Expression,
        token: Token,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        match token {
            Token::Question => self.parse_infix_ternary(left, r_bp, start),
            Token::As => self.parse_infix_cast(left, start),
            Token::Is => self.parse_infix_type_check(left, false, start),
            Token::NotIs => self.parse_infix_type_check(left, true, start),
            Token::Assign => self.parse_infix_assignment(left, r_bp, start),
            Token::PlusAssign
            | Token::MinusAssign
            | Token::StarAssign
            | Token::SlashAssign
            | Token::PercentAssign => self.parse_infix_compound_assign(left, token, r_bp, start),
            _ => self.parse_infix_binary(left, token, r_bp, start),
        }
    }

    fn parse_infix_ternary(
        &mut self,
        condition: Expression,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume '?'
        let then_expr = self.parse_expression_bp(0)?;
        self.expect(Token::Colon)?;
        let else_expr = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Ternary {
                condition: Box::new(condition),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span,
        ))
    }

    fn parse_infix_cast(
        &mut self,
        expr: Expression,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume 'as'
        let target_type = self.parse_type()?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Cast {
                expr: Box::new(expr),
                target_type,
            },
            span,
        ))
    }

    /// Parse `expr is Type` or `expr !is Type` (negated = true for !is).
    fn parse_infix_type_check(
        &mut self,
        expr: Expression,
        negated: bool,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume 'is' or '!is'
        let check_type = self.parse_type()?;
        let span = start.merge(self.previous_span());
        let type_check = self.make_expr(
            ExpressionKind::TypeCheck {
                expr: Box::new(expr),
                check_type,
            },
            span,
        );
        if negated {
            Ok(self.make_expr(
                ExpressionKind::Unary {
                    op: UnaryOp::LogicalNot,
                    operand: Box::new(type_check),
                },
                span,
            ))
        } else {
            Ok(type_check)
        }
    }

    fn parse_infix_assignment(
        &mut self,
        target: Expression,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume '='
        let value = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Assignment {
                target: Box::new(target),
                value: Box::new(value),
            },
            span,
        ))
    }

    fn parse_infix_compound_assign(
        &mut self,
        target: Expression,
        token: Token,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        // SAFETY: token is verified as compound-assign by caller (parse_infix dispatch guard)
        let op = compound_to_binary_op(&token).expect("token is compound-assign");
        self.advance();
        let value = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::CompoundAssignment {
                target: Box::new(target),
                op,
                value: Box::new(value),
            },
            span,
        ))
    }

    fn parse_infix_binary(
        &mut self,
        left: Expression,
        token: Token,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let op = self.token_to_binary_op_with_span(&token)?;
        let right = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
            },
            span,
        ))
    }

    /// Parse prefix expression (atoms + unary)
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
            Token::This => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::This, start))
            }
            // Identifier (including keywords used as identifiers like 'ptr', 'shared')
            Token::Identifier(_) => self.parse_identifier_expr(),
            Token::Ptr => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::Identifier("ptr".to_string()), start))
            }
            Token::Shared => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::Identifier("shared".to_string()), start))
            }
            Token::Volatile => {
                self.advance();
                Ok(self.make_expr(ExpressionKind::Identifier("volatile".to_string()), start))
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
            _ => Err(self.error(&format!(
                "Unexpected token in expression: {:?}",
                self.peek()
            ))),
        }
    }

    /// Parse `await expr` — suspends current async task until the future resolves.
    fn parse_await_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance(); // consume 'await'
        let future = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Await {
                future,
                timeout: None,
            },
            span,
        ))
    }

    /// Parse `async { block }` — an asynchronous block expression.
    fn parse_async_block_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        self.advance(); // consume 'async'
        if !self.check(&Token::LBrace) {
            return Err(self.error(crate::messages::ERR_EXPECTED_LBRACE_AFTER_ASYNC));
        }
        let block = self.parse_block()?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(ExpressionKind::AsyncBlock(block), span))
    }

    /// Parse identifier expression (variable, function call, struct init)
    fn parse_identifier_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let name = self.expect_identifier()?;

        // Struct init: User { name: "Alice", age: 25 }
        if self.check(&Token::LBrace) && self.is_struct_init_lookahead() {
            return self.parse_struct_init(name, start);
        }

        // Just an identifier
        Ok(self.make_expr(ExpressionKind::Identifier(name), start))
    }

    /// Lookahead to distinguish struct init from block
    fn is_struct_init_lookahead(&self) -> bool {
        let mut depth = 0;
        let mut i = self.pos();
        while i < self.token_count() {
            match self.token_at(i) {
                Token::LBrace => depth += 1,
                Token::RBrace => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                Token::Colon if depth == 1 => return true,
                Token::Semicolon if depth == 1 => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    /// Parse struct initialization
    fn parse_struct_init(&mut self, name: String, start: Span) -> Result<Expression, ParseError> {
        self.expect(Token::LBrace)?;
        let mut fields = vec![];

        while !self.check(&Token::RBrace) {
            let field_name = self.expect_identifier()?;
            self.expect(Token::Colon)?;
            let value = self.parse_expression()?;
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
        Ok(self.make_expr(ExpressionKind::StructInit { name, fields }, start))
    }

    /// Parse array literal
    fn parse_array_literal(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::LBracket)?;
        let mut elements = vec![];

        while !self.check(&Token::RBracket) {
            elements.push(self.parse_expression()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        self.expect(Token::RBracket)?;
        Ok(self.make_expr(ExpressionKind::ArrayInit(elements), start))
    }

    /// Parse unary operation
    fn parse_unary(&mut self, op: UnaryOp, start: Span) -> Result<Expression, ParseError> {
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

    /// Parse field access or method call: `object.field` or `object.method(...)`
    fn parse_postfix_dot(
        &mut self,
        left: Expression,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume .
        let field = self.expect_identifier()?;
        // Check if method call
        if self.check(&Token::LParen) {
            let args = self.parse_call_args()?;
            let span = start.merge(self.previous_span());
            Ok(self.make_expr(
                ExpressionKind::MethodCall {
                    object: Box::new(left),
                    method: field,
                    args,
                    generic_args: vec![],
                },
                span,
            ))
        } else {
            let span = start.merge(self.previous_span());
            Ok(self.make_expr(
                ExpressionKind::FieldAccess {
                    object: Box::new(left),
                    field,
                },
                span,
            ))
        }
    }

    /// Parse postfix operators
    fn parse_postfix(&mut self, left: Expression) -> Result<Expression, ParseError> {
        let start = left.span;
        match self.peek().clone() {
            Token::Dot => self.parse_postfix_dot(left, start),
            Token::SafeNav => {
                self.advance();
                let field = self.expect_identifier()?;
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::SafeFieldAccess {
                        object: Box::new(left),
                        field,
                    },
                    span,
                ))
            }
            Token::LBracket => {
                self.advance();
                let index = self.parse_expression()?;
                self.expect(Token::RBracket)?;
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::IndexAccess {
                        object: Box::new(left),
                        index: Box::new(index),
                    },
                    span,
                ))
            }
            Token::LParen => {
                self.advance(); // consume LParen
                let args = self.parse_call_args_content()?;
                // parse_call_args_content already expects and consumes RParen
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::FunctionCall {
                        callee: Box::new(left),
                        args,
                        generic_args: vec![],
                    },
                    span,
                ))
            }
            Token::PlusPlus => {
                self.advance();
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(ExpressionKind::PostIncrement(Box::new(left)), span))
            }
            Token::MinusMinus => {
                self.advance();
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(ExpressionKind::PostDecrement(Box::new(left)), span))
            }
            Token::ColonColon => {
                self.advance();
                let name = self.expect_identifier()?;
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::ScopedPath {
                        namespace: Box::new(left),
                        name,
                    },
                    span,
                ))
            }
            _ => Err(self.error(crate::messages::ERR_UNEXPECTED_POSTFIX)),
        }
    }

    /// Parse function call arguments (expects to be at LParen)
    pub fn parse_call_args(&mut self) -> Result<Vec<Expression>, ParseError> {
        self.expect(Token::LParen)?;
        self.parse_call_args_content()
    }

    /// Parse argument list content (after LParen has been consumed)
    pub fn parse_call_args_content(&mut self) -> Result<Vec<Expression>, ParseError> {
        let mut args = vec![];
        if !self.check(&Token::RParen) {
            loop {
                args.push(self.parse_expression()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }
        self.expect(Token::RParen)?;
        Ok(args)
    }

    /// Parse malloc<T>(count) or malloc(count)
    fn parse_malloc(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::Malloc)?;

        // Parse optional type parameter <T>
        let target_type = if self.match_token(&Token::Less) {
            let ty = self.parse_type()?;
            self.expect(Token::Greater)?;
            ty
        } else {
            // If no type specified, use inferred type
            AxleType::Inferred
        };

        self.expect(Token::LParen)?;
        let count = self.parse_expression()?;
        self.expect(Token::RParen)?;
        Ok(self.make_expr(
            ExpressionKind::Malloc {
                target_type,
                count: Box::new(count),
            },
            start,
        ))
    }

    /// Parse new ClassName(args)
    fn parse_new(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::New)?;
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

    /// Parse parenthesis, tuple, or lambda
    fn parse_paren_or_tuple_or_lambda(&mut self) -> Result<Expression, ParseError> {
        let start: Span = self.current_span();
        let saved_pos = self.pos();

        // Try lambda
        if let Ok(lambda) = self.try_parse_lambda(start) {
            return Ok(lambda);
        }

        // Backtrack and try parenthesis/tuple
        self.set_pos(saved_pos);
        self.parse_paren_or_tuple()
    }

    /// Try to parse single-parameter lambda: `x => expr`
    fn try_parse_lambda_single(&mut self, start: Span) -> Result<Expression, ParseError> {
        if let Token::Identifier(_) = self.peek() {
            let saved_pos = self.pos();
            self.advance();
            if self.check(&Token::FatArrow) {
                self.set_pos(saved_pos);
                let param_name = self.expect_identifier()?;
                self.expect(Token::FatArrow)?;
                let body_expr = self.parse_expression()?;
                return Ok(self.make_expr(
                    ExpressionKind::Lambda {
                        params: vec![LambdaParam {
                            name: param_name,
                            param_type: None,
                        }],
                        body: LambdaBody::Expression(Box::new(body_expr)),
                        is_async: false,
                    },
                    start,
                ));
            }
            self.set_pos(saved_pos);
        }
        Err(self.error(crate::messages::ERR_NOT_A_LAMBDA))
    }

    /// Try to parse multi-parameter lambda: `(x) => expr`, `(x, y) => expr`, `() => expr`
    fn try_parse_lambda_multi(&mut self, start: Span) -> Result<Expression, ParseError> {
        if !self.check(&Token::LParen) {
            return Err(self.error(crate::messages::ERR_NOT_A_LAMBDA));
        }

        let saved_pos = self.pos();
        self.advance(); // consume (

        // Try to parse parameter list
        let mut params = vec![];
        let mut is_lambda = false;

        if !self.check(&Token::RParen) {
            // Parse first param
            if let Token::Identifier(first_name) = self.peek() {
                let first_name = first_name.clone();
                self.advance();
                params.push(LambdaParam {
                    name: first_name,
                    param_type: None,
                });

                // Look for comma and more params
                while self.match_token(&Token::Comma) {
                    if let Token::Identifier(name) = self.peek() {
                        let name = name.clone();
                        self.advance();
                        params.push(LambdaParam {
                            name,
                            param_type: None,
                        });
                    } else {
                        self.set_pos(saved_pos);
                        return Err(self.error(crate::messages::ERR_EXPECTED_LAMBDA_PARAM_NAME));
                    }
                }

                // Check if we have => after )
                if self.check(&Token::RParen) {
                    self.advance(); // consume )
                    if self.check(&Token::FatArrow) {
                        is_lambda = true;
                    }
                }
            }
        } else {
            // Empty params () => expr
            self.advance(); // consume )
            if self.check(&Token::FatArrow) {
                is_lambda = true;
            }
        }

        if is_lambda {
            self.expect(Token::FatArrow)?;
            let body_expr = self.parse_expression()?;
            return Ok(self.make_expr(
                ExpressionKind::Lambda {
                    params,
                    body: LambdaBody::Expression(Box::new(body_expr)),
                    is_async: false,
                },
                start,
            ));
        }

        self.set_pos(saved_pos);
        Err(self.error(crate::messages::ERR_NOT_A_LAMBDA))
    }

    /// Try to parse lambda expression (single or multi-param variants)
    fn try_parse_lambda(&mut self, start: Span) -> Result<Expression, ParseError> {
        // Try single-param lambda first: x => expr
        if let Ok(expr) = self.try_parse_lambda_single(start) {
            return Ok(expr);
        }

        // Try multi-param lambda: (x, y) => expr or () => expr
        self.try_parse_lambda_multi(start)
    }

    /// Parse parenthesis or tuple
    fn parse_paren_or_tuple(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::LParen)?;
        let first = self.parse_expression()?;

        if self.match_token(&Token::Comma) {
            // Tuple
            let mut elements = vec![first];
            loop {
                elements.push(self.parse_expression()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RParen)?;
            Ok(self.make_expr(ExpressionKind::TupleInit(elements), start))
        } else {
            // Simple grouping
            self.expect(Token::RParen)?;
            Ok(first)
        }
    }

    /// Parse string or string interpolation
    fn parse_string_or_interpolation(
        &mut self,
        s: String,
        start: Span,
    ) -> Result<Expression, ParseError> {
        if !s.contains("${") {
            return Ok(self.make_expr(ExpressionKind::StringLiteral(s), start));
        }

        let mut parts = vec![];
        let mut remaining = s.as_str();

        while let Some(idx) = remaining.find("${") {
            if idx > 0 {
                parts.push(StringPart::Literal(remaining[..idx].to_string()));
            }
            remaining = &remaining[idx + 2..];

            let end = remaining
                .find('}')
                .ok_or(self.error("Unterminated string interpolation"))?;
            let expr_str = &remaining[..end];
            remaining = &remaining[end + 1..];

            // Parse interpolated expression
            let expr_offset = s.len() - remaining.len();
            let expr = self.parse_interpolated_expression_inner(expr_str, start, expr_offset)?;
            parts.push(StringPart::Expression(Box::new(expr)));
        }

        if !remaining.is_empty() {
            parts.push(StringPart::Literal(remaining.to_string()));
        }

        Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), start))
    }

    /// Parse a single interpolated expression within a string literal.
    /// Isolates re-entrant lexer + parser invocation with proper error remapping.
    ///
    /// # Arguments
    /// * `expr_str` - The expression code to parse (without `${` and `}`)
    /// * `string_start` - Span of the containing string literal in source
    /// * `expr_offset` - Byte offset of expression start within the string content
    ///
    /// # Returns
    /// Parsed expression with spans remapped to source coordinates
    fn parse_interpolated_expression_inner(
        &self,
        expr_str: &str,
        string_start: Span,
        expr_offset: usize,
    ) -> Result<Expression, ParseError> {
        let expr_tokens = axle_lexer::tokenize(expr_str).map_err(|lex_errors| {
            use crate::error::lex_errors_to_parse_error;
            lex_errors_to_parse_error(lex_errors)
        })?;
        let mut sub_parser = Parser::new(expr_tokens);
        sub_parser
            .parse_expression()
            .map_err(|err| self.remap_sub_parser_span(err, string_start, expr_offset))
    }

    /// Remap error span from sub-parser coordinates to source coordinates
    /// Used for string interpolation and similar nested parsing contexts
    ///
    /// # Arguments
    /// * `err` - ParseError with span relative to sub-parser
    /// * `string_start` - Span of the string literal in source
    /// * `expr_offset` - Byte offset of expression within string content
    fn remap_sub_parser_span(
        &self,
        mut err: ParseError,
        string_start: Span,
        expr_offset: usize,
    ) -> ParseError {
        // Map error span from expr_str coordinates back to source coordinates
        // offset = string_start.start (quote pos) + 1 (past quote) + expr_offset (position in string)
        // SAFETY: String content size never exceeds u32::MAX in practice.
        // Axle enforces a 4 GiB file size limit via Span using u32.
        let expr_offset_u32 = u32::try_from(expr_offset).unwrap_or(u32::MAX);
        let base_offset = string_start
            .start
            .saturating_add(1)
            .saturating_add(expr_offset_u32);
        err.span.start = err.span.start.saturating_add(base_offset);
        err.span.end = err.span.end.saturating_add(base_offset);
        err
    }

    /// Parse match expression (no parens around value, unlike match statement)
    fn parse_match_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::Match)?;
        let value = Box::new(self.parse_expression()?);
        self.expect(Token::LBrace)?;
        let arms = self.parse_match_arms(false)?;
        self.expect(Token::RBrace)?;

        Ok(self.make_expr(ExpressionKind::Match { value, arms }, start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::tokenize;

    fn parse_expr_ok(source: &str) -> Expression {
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        parser.parse_expression().expect("Parse failed")
    }

    #[test]
    fn test_integer_literal() {
        let expr = parse_expr_ok("42");
        assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
    }

    #[test]
    fn test_binary_add() {
        let expr = parse_expr_ok("1 + 2");
        assert!(matches!(expr.kind, ExpressionKind::Binary { .. }));
    }

    #[test]
    fn test_ternary() {
        let expr = parse_expr_ok("a > b ? 1 : 2");
        assert!(matches!(expr.kind, ExpressionKind::Ternary { .. }));
    }

    #[test]
    fn test_function_call() {
        let expr = parse_expr_ok("foo(1, 2)");
        assert!(matches!(expr.kind, ExpressionKind::FunctionCall { .. }));
    }

    #[test]
    fn test_field_access() {
        let expr = parse_expr_ok("x.y");
        assert!(matches!(expr.kind, ExpressionKind::FieldAccess { .. }));
    }

    #[test]
    fn test_method_call() {
        let expr = parse_expr_ok("x.foo(42)");
        assert!(matches!(expr.kind, ExpressionKind::MethodCall { .. }));
    }

    #[test]
    fn test_array_init() {
        let expr = parse_expr_ok("[1, 2, 3]");
        assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
    }
}
