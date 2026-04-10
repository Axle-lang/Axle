use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{
    AxleType, Block, CatchClause, ExpressionKind, ForPattern, MatchArm, Mutability, Pattern, ResourceDecl,
    Span, Statement, StatementKind, SwitchCase, VariableDecl,
};

impl Parser {
    /// Parse statement - dispatcher
    pub fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();

        match self.peek() {
            Token::LBrace => {
                let block = self.parse_block()?;
                Ok(Statement::new(StatementKind::Block(Box::new(block)), start))
            }
            Token::If => self.parse_if(),
            Token::For => self.parse_for_or_foreach(),
            Token::While => self.parse_while(),
            Token::Do => self.parse_do_while(),
            Token::Switch => self.parse_switch(),
            Token::Match => self.parse_match(),
            Token::Break => {
                self.advance();
                self.match_token(&Token::Semicolon);
                Ok(Statement::new(StatementKind::Break, start))
            }
            Token::Continue => {
                self.advance();
                self.match_token(&Token::Semicolon);
                Ok(Statement::new(StatementKind::Continue, start))
            }
            Token::Return => self.parse_return(),
            Token::Defer => self.parse_defer(),
            Token::Unset => self.parse_unset(),
            Token::Throw => self.parse_throw(),
            Token::Try => self.parse_try(),
            Token::Synchronized => self.parse_synchronized(),
            Token::Free => self.parse_free(),
            Token::Super => {
                self.advance();
                let args = self.parse_call_args()?;
                self.match_token(&Token::Semicolon);
                Ok(Statement::new(StatementKind::SuperCall { args }, start))
            }
            _ if self.is_variable_decl_start() => {
                let decl = self.parse_variable_decl()?;
                Ok(Statement::new(StatementKind::VariableDecl(decl), start))
            }
            Token::Fn | Token::Class | Token::Struct | Token::Interface | Token::Enum | Token::TypeAlias => {
                let decl = self.parse_declaration()?;
                Ok(Statement::new(StatementKind::Declaration(decl), start))
            }
            _ => {
                let expr = self.parse_expression()?;
                self.match_token(&Token::Semicolon);
                Ok(Statement::new(StatementKind::Expression(expr), start))
            }
        }
    }

    /// Parse block { statements }
    pub fn parse_block(&mut self) -> Result<Block, ParseError> {
        let start = self.current_span();
        self.expect(Token::LBrace)?;

        let mut statements = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            statements.push(self.parse_statement()?);
        }

        self.expect(Token::RBrace)?;
        Ok(Block::new(statements, start))
    }

    /// Parse if statement
    fn parse_if(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::If)?;
        self.expect(Token::LParen)?;
        let condition = self.parse_expression()?;
        self.expect(Token::RParen)?;
        let then_block = self.parse_block()?;

        let (else_block, else_if) = if self.match_token(&Token::Else) {
            if self.check(&Token::If) {
                // else if - parse as nested if statement
                let else_if_stmt = Box::new(self.parse_if()?);
                (None, Some(else_if_stmt))
            } else {
                // else block
                let else_blk = self.parse_block()?;
                (Some(else_blk), None)
            }
        } else {
            (None, None)
        };

        Ok(Statement::new(
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            },
            start,
        ))
    }

    /// Parse for or foreach loop
    /// Tries three variants: simple for-of/in (no parens), typed for-of/in (parens + type), classic for loop
    fn parse_for_or_foreach(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::For)?;

        // Try: for pattern of/in expression { body }  (no parens)
        if self.check_identifier() || self.check(&Token::LBracket) {
            let saved_pos = self.pos();
            if let Ok(stmt) = self.try_parse_for_of_or_in_simple(start) {
                return Ok(stmt);
            }
            self.set_pos(saved_pos);
        }

        // Try: for (type pattern of/in expr) or for (pattern of/in expr) or classic for
        self.expect(Token::LParen)?;
        let saved_pos = self.pos();
        let saved_errors = self.take_errors();

        // Try pattern without type first (e.g., for ([x, y] of pairs) or for (n of nums))
        if self.check(&Token::LBracket) || self.check(&Token::LParen) || self.check_identifier() {
            if let Ok(stmt) = self.try_parse_for_of_or_in_untyped(start) {
                return Ok(stmt);
            }
            self.set_pos(saved_pos);
            let speculation_errors = self.take_errors();
            for err in &saved_errors {
                self.add_error(err.clone());
            }
            drop(speculation_errors);
        }

        // Try type + pattern (e.g., for (i64 x of nums))
        if self.is_variable_decl_start() {
            if let Ok(stmt) = self.try_parse_for_of_or_in_typed(start) {
                return Ok(stmt);
            }
        }

        // Not for-of/in, backtrack and parse classic for loop
        self.set_pos(saved_pos);
        let speculation_errors = self.take_errors();
        for err in &saved_errors {
            self.add_error(err.clone());
        }
        drop(speculation_errors);

        self.parse_for_classic(start)
    }

    /// Parse: for pattern of/in expression { body }
    /// Called only when we've already determined pattern is next
    fn try_parse_for_of_or_in_simple(&mut self, start: Span) -> Result<Statement, ParseError> {
        let pattern = self.try_parse_for_pattern()?;
        if !self.check(&Token::Of) && !self.check(&Token::In) {
            return Err(self.error("Expected 'of' or 'in' in for-of/for-in loop"));
        }
        let is_of = self.match_token(&Token::Of);
        if !is_of {
            self.expect(Token::In)?;
        }
        let iterable = self.parse_expression()?;
        let body = self.parse_block()?;

        let kind = if is_of {
            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            }
        } else {
            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            }
        };
        Ok(Statement::new(kind, start))
    }

    /// Parse: for (pattern of/in expression) { body }
    /// No type annotation, just pattern directly
    /// Assumes opening paren already consumed
    fn try_parse_for_of_or_in_untyped(&mut self, start: Span) -> Result<Statement, ParseError> {
        let pattern = self.try_parse_for_pattern()?;
        if !self.check(&Token::Of) && !self.check(&Token::In) {
            return Err(self.error("Expected 'of' or 'in' in for-of/for-in loop"));
        }
        let is_of = self.match_token(&Token::Of);
        if !is_of {
            self.expect(Token::In)?;
        }
        let iterable = self.parse_expression()?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;

        let kind = if is_of {
            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            }
        } else {
            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            }
        };
        Ok(Statement::new(kind, start))
    }

    /// Parse: for (type pattern of/in expression) { body }
    /// Assumes opening paren already consumed
    fn try_parse_for_of_or_in_typed(&mut self, start: Span) -> Result<Statement, ParseError> {
        self.parse_type()?; // Parse and discard type (used for lookahead only)
        let pattern = self.try_parse_for_pattern()?;
        if !self.check(&Token::Of) && !self.check(&Token::In) {
            return Err(self.error("Expected 'of' or 'in' in for-of/for-in loop"));
        }
        let is_of = self.match_token(&Token::Of);
        if !is_of {
            self.expect(Token::In)?;
        }
        let iterable = self.parse_expression()?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;

        let kind = if is_of {
            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            }
        } else {
            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            }
        };
        Ok(Statement::new(kind, start))
    }

    /// Parse classic C-style for loop: for (init; cond; update) { body }
    /// Assumes opening paren already consumed
    fn parse_for_classic(&mut self, start: Span) -> Result<Statement, ParseError> {
        let init = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(Box::new(self.parse_for_init()?))
        };
        self.expect(Token::Semicolon)?;

        let condition = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect(Token::Semicolon)?;

        let update = if self.check(&Token::RParen) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;

        Ok(Statement::new(
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            },
            start,
        ))
    }

    /// Try to parse a for pattern (identifier or destructured list)
    /// Does not consume on failure
    fn try_parse_for_pattern(&mut self) -> Result<ForPattern, ParseError> {
        if self.check(&Token::LBracket) {
            // Destructuring with brackets: [x, y, z]
            self.advance(); // consume '['
            let mut names = vec![];
            loop {
                if let Token::Identifier(name) = &self.peek() {
                    names.push(name.clone());
                    self.advance();
                } else {
                    return Err(self.error("Expected identifier in destructuring pattern"));
                }
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RBracket)?;
            Ok(ForPattern::Destructure(names))
        } else if self.check(&Token::LParen) {
            // Destructuring with parens: (x, y, z)
            self.advance(); // consume '('
            let mut names = vec![];
            loop {
                if let Token::Identifier(name) = &self.peek() {
                    names.push(name.clone());
                    self.advance();
                } else {
                    return Err(self.error("Expected identifier in destructuring pattern"));
                }
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RParen)?;
            Ok(ForPattern::Destructure(names))
        } else if let Token::Identifier(name) = &self.peek() {
            // Simple identifier: x or item
            let name = name.clone();
            self.advance();
            Ok(ForPattern::Identifier(name))
        } else {
            Err(self.error("Expected identifier or destructuring pattern in for loop"))
        }
    }

    fn parse_variable_modifiers(&mut self) -> (bool, bool, bool, bool) {
        let is_const = self.match_token(&Token::Const);
        let is_shared = self.match_token(&Token::Shared);
        // Atomic is no longer a keyword - atomic<T> is a type wrapper
        let is_volatile = self.match_token(&Token::Volatile);
        (is_const, is_shared, false, is_volatile)
    }

    /// Parse for loop initialization
    /// Note: WITHOUT consuming trailing semicolon (for loop context handles it)
    fn parse_for_init(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        if self.is_variable_decl_start() {
            // Handle let keyword
            if self.match_token(&Token::Let) {
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let var_type = self.parse_type()?;

                let initializer = if self.match_token(&Token::Assign) {
                    Some(self.parse_expression()?)
                } else {
                    None
                };

                let decl = VariableDecl {
                    name,
                    var_type: Some(var_type),
                    mutability: Mutability::Mutable,
                    initializer,
                    is_shared: false,
                    is_atomic: false,
                    is_volatile: false,
                    span: start,
                };
                return Ok(Statement::new(StatementKind::VariableDecl(decl), start));
            }

            // Parse optional modifiers: [const] [shared|atomic|volatile]
            let (is_const, is_shared, is_atomic, is_volatile) = self.parse_variable_modifiers();

            // Official syntax: name : type
            let name = self.expect_identifier()?;
            self.expect(Token::Colon)?;
            let var_type = self.parse_type()?;

            let initializer = if self.match_token(&Token::Assign) {
                Some(self.parse_expression()?)
            } else {
                None
            };

            let mutability = if is_const {
                Mutability::Const
            } else {
                Mutability::Mutable
            };

            let decl = VariableDecl {
                name,
                var_type: Some(var_type),
                mutability,
                initializer,
                is_shared,
                is_atomic,
                is_volatile,
                span: start,
            };
            Ok(Statement::new(StatementKind::VariableDecl(decl), start))
        } else {
            let expr = self.parse_expression()?;
            Ok(Statement::new(StatementKind::Expression(expr), start))
        }
    }

    /// Parse while loop
    fn parse_while(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::While)?;
        self.expect(Token::LParen)?;
        let condition = self.parse_expression()?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;

        Ok(Statement::new(
            StatementKind::While { condition, body },
            start,
        ))
    }

    /// Parse do-while loop
    fn parse_do_while(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Do)?;
        let body = self.parse_block()?;
        self.expect(Token::While)?;
        self.expect(Token::LParen)?;
        let condition = self.parse_expression()?;
        self.expect(Token::RParen)?;
        self.expect(Token::Semicolon)?;

        Ok(Statement::new(
            StatementKind::DoWhile { body, condition },
            start,
        ))
    }

    /// Parse switch statement
    fn parse_switch(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Switch)?;
        self.expect(Token::LParen)?;
        let value = self.parse_expression()?;
        self.expect(Token::RParen)?;
        self.expect(Token::LBrace)?;

        let mut cases = vec![];
        let mut default = None;

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            if self.match_token(&Token::Case) {
                let case_start = self.current_span();
                let case_value = self.parse_expression()?;
                self.expect(Token::Colon)?;

                let mut body_stmts = vec![];
                while !self.check(&Token::Case)
                    && !self.check(&Token::Default)
                    && !self.check(&Token::RBrace)
                {
                    body_stmts.push(self.parse_statement()?);
                }

                cases.push(SwitchCase {
                    value: case_value,
                    body: Block::new(body_stmts, case_start),
                    span: case_start,
                });
            } else if self.match_token(&Token::Default) {
                self.expect(Token::Colon)?;

                let mut body_stmts = vec![];
                while !self.check(&Token::Case)
                    && !self.check(&Token::Default)
                    && !self.check(&Token::RBrace)
                {
                    body_stmts.push(self.parse_statement()?);
                }

                default = Some(Block::new(body_stmts, self.current_span()));
            } else {
                return Err(self.error("Expected 'case' or 'default' in switch"));
            }
        }

        self.expect(Token::RBrace)?;

        Ok(Statement::new(
            StatementKind::Switch {
                value,
                cases,
                default,
            },
            start,
        ))
    }

    /// Parse match statement
    fn parse_match(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Match)?;

        // Parentheses are optional: match (expr) or match expr
        let has_parens = self.match_token(&Token::LParen);
        let value = self.parse_expression()?;
        if has_parens {
            self.expect(Token::RParen)?;
        }

        self.expect(Token::LBrace)?;

        let mut arms = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let arm_start = self.current_span();
            let pattern = self.parse_pattern()?;
            self.expect(Token::FatArrow)?;
            let body = self.parse_expression()?;

            // Match arms are normally separated by comma or semicolon
            // But before closing brace, no separator is needed
            if !self.check(&Token::RBrace) {
                // Must consume either a comma or semicolon
                if !self.match_token(&Token::Comma) && !self.match_token(&Token::Semicolon) {
                    return Err(self.error("Expected ',' or ';' between match arms"));
                }
            }

            arms.push(MatchArm {
                pattern,
                body,
                span: arm_start,
            });
        }

        self.expect(Token::RBrace)?;

        Ok(Statement::new(StatementKind::Match { value, arms }, start))
    }

    /// Parse return statement
    fn parse_return(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Return)?;

        let expr = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };

        self.expect(Token::Semicolon)?;
        Ok(Statement::new(StatementKind::Return(expr), start))
    }

    /// Parse defer statement
    fn parse_defer(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Defer)?;

        // Can be either a single statement or a block
        let stmt = if self.check(&Token::LBrace) {
            let block = self.parse_block()?;
            // Wrap block in a Block statement
            Box::new(Statement::new(StatementKind::Block(Box::new(block)), start))
        } else {
            Box::new(self.parse_statement()?)
        };

        Ok(Statement::new(StatementKind::Defer(stmt), start))
    }

    /// Parse unset statement
    fn parse_unset(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Unset)?;
        let var_name = self.expect_identifier()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(Statement::new(StatementKind::Unset(var_name), start))
    }

    /// Parse throw statement
    fn parse_throw(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Throw)?;
        let expr = self.parse_expression()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(Statement::new(StatementKind::Throw(expr), start))
    }

    /// Parse try-catch or try-with-resources
    fn parse_try(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Try)?;

        // Check for try-with-resources: try (resource declarations)
        if self.check(&Token::LParen) {
            self.advance();
            let mut resources = vec![];

            loop {
                let res_start = self.current_span();
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let resource_type = self.parse_type()?;
                self.expect(Token::Assign)?;
                let initializer = self.parse_expression()?;

                resources.push(ResourceDecl {
                    name,
                    resource_type,
                    initializer,
                    span: res_start,
                });

                if !self.match_token(&Token::Semicolon) {
                    break;
                }
            }

            self.expect(Token::RParen)?;
            let body = self.parse_block()?;

            return Ok(Statement::new(
                StatementKind::TryResources { resources, body },
                start,
            ));
        }

        // Regular try-catch
        let try_block = self.parse_block()?;
        let mut catches = vec![];

        while self.match_token(&Token::Catch) {
            let catch_start = self.current_span();
            self.expect(Token::LParen)?;
            let exception_type = self.parse_type()?;
            let variable_name = self.expect_identifier()?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;

            catches.push(CatchClause {
                exception_type,
                variable_name,
                body,
                span: catch_start,
            });
        }

        if catches.is_empty() {
            return Err(self.error("try statement must have at least one catch block"));
        }

        Ok(Statement::new(
            StatementKind::TryCatch { try_block, catches },
            start,
        ))
    }

    /// Parse synchronized block
    fn parse_synchronized(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Synchronized)?;

        let lock = if self.check(&Token::LParen) {
            self.advance(); // consume LParen
            let expr = self.parse_expression()?;
            self.expect(Token::RParen)?;
            Some(Box::new(expr))
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(Statement::new(
            StatementKind::Synchronized { lock, body },
            start,
        ))
    }

    /// Parse free statement
    fn parse_free(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Free)?;
        self.expect(Token::LParen)?;
        let expr = self.parse_expression()?;
        self.expect(Token::RParen)?;
        self.expect(Token::Semicolon)?;

        Ok(Statement::new(StatementKind::Free(expr), start))
    }

    /// Parse pattern (for match)
    pub fn parse_pattern(&mut self) -> Result<Pattern, ParseError> {
        let start = self.current_span();
        match self.peek() {
            Token::Identifier(_) => {
                let mut name = self.expect_identifier()?;

                // Handle scoped paths: Color::Red
                if self.match_token(&Token::ColonColon) {
                    let variant_name = self.expect_identifier()?;
                    name = format!("{}::{}", name, variant_name);
                }

                // Could be a binding or a variant
                if self.check(&Token::LParen) {
                    // Variant pattern: Some(x)
                    self.advance();
                    let mut bindings = vec![];
                    if !self.check(&Token::RParen) {
                        loop {
                            bindings.push(self.expect_identifier()?);
                            if !self.match_token(&Token::Comma) {
                                break;
                            }
                        }
                    }
                    self.expect(Token::RParen)?;
                    Ok(Pattern::Variant { name, bindings })
                } else {
                    // Binding pattern: x
                    Ok(Pattern::Binding(name))
                }
            }
            Token::IntLiteral(v) => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::IntLiteral(v), start);
                Ok(Pattern::Literal(expr))
            }
            Token::StringLiteral(s) => {
                let s = s.clone();
                self.advance();
                let expr = self.make_expr(ExpressionKind::StringLiteral(s), start);
                Ok(Pattern::Literal(expr))
            }
            Token::True => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::BoolLiteral(true), start);
                Ok(Pattern::Literal(expr))
            }
            Token::False => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::BoolLiteral(false), start);
                Ok(Pattern::Literal(expr))
            }
            Token::Null => {
                self.advance();
                let expr = self.make_expr(ExpressionKind::NullLiteral, start);
                Ok(Pattern::Literal(expr))
            }
            Token::Tilde => {
                self.advance();
                Ok(Pattern::Wildcard)
            }
            _ => Err(self.error(&format!("Expected pattern, got {:?}", self.peek()))),
        }
    }

    /// Parse variable declaration
    pub fn parse_variable_decl(&mut self) -> Result<VariableDecl, ParseError> {
        let start = self.current_span();

        // Handle TypeScript-like "let" keyword
        if self.match_token(&Token::Let) {
            // After "let", expect: "name" or "name : type", then optional "= value"
            let name = self.expect_identifier()?;

            // Type annotation is optional; can be inferred from initializer
            let var_type = if self.match_token(&Token::Colon) {
                Some(self.parse_type()?)
            } else {
                None
            };

            let initializer = if self.match_token(&Token::Assign) {
                Some(self.parse_expression()?)
            } else {
                None
            };

            // Semicolon is optional (for newline-based syntax)
            self.match_token(&Token::Semicolon);

            return Ok(VariableDecl {
                name,
                var_type,
                initializer,
                mutability: Mutability::Mutable,
                is_shared: false,
                is_atomic: false,
                is_volatile: false,
                span: start,
            });
        }

        // Parse optional modifiers (const, shared, atomic, volatile)
        let (is_const, is_shared, is_atomic, is_volatile) = self.parse_variable_modifiers();

        // Official syntax: "name : type" or "name" with inferred type
        let name = self.expect_identifier()?;

        // Type annotation is optional in new syntax
        let var_type = if self.match_token(&Token::Colon) {
            let ty = self.parse_type()?;
            // Handle C-style array declaration: int name[] or int name[size]
            Some(self.parse_array_suffix(ty)?)
        } else {
            None  // Type will be inferred from initializer
        };

        // Parse optional initializer
        let initializer = if self.match_token(&Token::Assign) {
            Some(self.parse_expression()?)
        } else {
            None
        };

        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);

        // Determine mutability: const = immutable, otherwise mutable
        let mutability = if is_const {
            Mutability::Const
        } else {
            Mutability::Mutable
        };

        Ok(VariableDecl {
            name,
            var_type,
            initializer,
            mutability,
            is_shared,
            is_atomic,
            is_volatile,
            span: start,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_parse_if_statement() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "if (x > 0) { let y : i32 = 1; } else { let y : i32 = 2; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => match stmt.kind {
                StatementKind::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    assert!(!then_block.statements.is_empty());
                    assert!(else_block.is_some());
                }
                _ => panic!("Expected if statement"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_loop() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "for (let i : i32 = 0; i < 10; i++) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForLoop { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_in_simple() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "for i in items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForIn { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_of_simple() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "for item of items { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_of_destructure() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "for [key, value] of entries { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_for_loops_integration() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;

        // Test 1: for i in array
        let source1 = "for i in items { x = x + 1; }";
        let tokens1 = tokenize(source1).expect("Tokenize failed");
        let mut parser1 = Parser::new(tokens1);
        match parser1.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForIn { .. }))
            }
            Err(e) => panic!("Parse error for-in: {:?}", e),
        }

        // Test 2: for item of items
        let source2 = "for item of items { print(item); }";
        let tokens2 = tokenize(source2).expect("Tokenize failed");
        let mut parser2 = Parser::new(tokens2);
        match parser2.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }))
            }
            Err(e) => panic!("Parse error for-of: {:?}", e),
        }

        // Test 3: for [x, y] of pairs
        let source3 = "for [x, y] of pairs { sum = x + y; }";
        let tokens3 = tokenize(source3).expect("Tokenize failed");
        let mut parser3 = Parser::new(tokens3);
        match parser3.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForOf { .. }))
            }
            Err(e) => panic!("Parse error for-of destructure: {:?}", e),
        }
    }

    #[test]
    fn test_parse_while_loop() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "while (condition) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::While { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_return_statement() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "return 42;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Return { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_break_statement() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "break;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Break));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_continue_statement() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "continue;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Continue));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_defer_statement() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "defer cleanup();";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Defer { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_try_catch() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "try { risky(); } catch (IOException e) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::TryCatch { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_throw_statement() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "throw IOException();";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::Throw { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    // ============================================================================
    // ATOMIC TYPE IN VARIABLE DECLARATIONS
    // ============================================================================

    #[test]
    fn test_parse_atomic_i32_variable() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "let counter : atomic<i32> = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_i64_variable() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "let bigCounter : atomic<i64> = 1000;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_boolean_variable() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "let flag : atomic<boolean> = true;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_multiple_atomic_variables() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "
            let a : atomic<i32> = 1;
            let b : atomic<i64> = 100;
            let c : atomic<boolean> = false;
        ";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        // Parse first variable
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on first: {:?}", e),
        }

        // Parse second variable
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on second: {:?}", e),
        }

        // Parse third variable
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on third: {:?}", e),
        }
    }

    #[test]
    fn test_parse_const_with_atomic_type() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        let source = "const INITIAL : atomic<i32> = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_multiple_atomic_types() {
        use crate::Parser;
        use axle_ast::tokenize;
        use axle_ast::StatementKind;
        // Test that atomic types work in variable declarations at statement level
        let source = "let v1 : atomic<i32> = 0; let v2 : atomic<i64> = 100;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        // Parse first statement
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on first: {:?}", e),
        }

        // Parse second statement
        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::VariableDecl { .. }));
            }
            Err(e) => panic!("Parse error on second: {:?}", e),
        }
    }
}
