use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{Block, CatchClause, MatchArm, ResourceDecl, Statement, StatementKind, SwitchCase};
use axle_lexer::Token;

impl Parser {
    /// Parse statement - dispatcher
    pub fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();

        match self.peek() {
            Token::LBrace => {
                // Block of statements (not an expression)
                let block = self.parse_block()?;
                // Return block as a statement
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
                self.expect(Token::Semicolon)?;
                Ok(Statement::new(StatementKind::Break, start))
            }
            Token::Continue => {
                self.advance();
                self.expect(Token::Semicolon)?;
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
                self.expect(Token::Semicolon)?;
                Ok(Statement::new(StatementKind::SuperCall { args }, start))
            }
            _ if self.is_variable_decl_start() => {
                let decl = self.parse_variable_decl()?;
                Ok(Statement::new(StatementKind::VariableDecl(decl), start))
            }
            Token::Function
            | Token::Class
            | Token::Struct
            | Token::Interface
            | Token::Enum
            | Token::TypeAlias => {
                let decl = self.parse_declaration()?;
                Ok(Statement::new(StatementKind::Declaration(decl), start))
            }
            _ => {
                // Expression statement
                let expr = self.parse_expression()?;
                self.expect(Token::Semicolon)?;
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
    fn parse_for_or_foreach(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::For)?;

        // Check if this is a simple foreach without parens: for identifier in expression
        if let Token::Identifier(var_name) = &self.peek() {
            let var_name = var_name.clone();
            let saved_pos = self.pos();
            self.advance(); // consume identifier

            if self.check(&Token::In) {
                // It's a simple foreach: for x in range
                self.advance(); // consume 'in'
                let iterable = self.parse_expression()?;
                let body = self.parse_block()?;
                return Ok(Statement::new(
                    StatementKind::ForEach {
                        variable: var_name,
                        iterable,
                        body,
                    },
                    start,
                ));
            }

            // Not a foreach, backtrack
            self.set_pos(saved_pos);
        }

        // Classic for loop with parens: for (...)
        self.expect(Token::LParen)?;

        // Look ahead to distinguish for vs foreach
        // for (type name in iterable) or for (init; cond; update)
        let saved_pos = self.pos();

        // Try foreach first: type identifier in expression
        // In C++ style: type name in expression
        if self.is_variable_decl_start() {
            // Try to parse type and name
            let _ = self.parse_type(); // consume type
            if let Token::Identifier(name) = &self.peek() {
                let name = name.clone();
                self.advance();
                if self.check(&Token::In) {
                    // It's a foreach
                    self.advance(); // consume 'in'
                    let iterable = self.parse_expression()?;
                    self.expect(Token::RParen)?;
                    let body = self.parse_block()?;
                    return Ok(Statement::new(
                        StatementKind::ForEach {
                            variable: name,
                            iterable,
                            body,
                        },
                        start,
                    ));
                }
            }
        }

        // Not foreach, backtrack and parse traditional for loop
        self.set_pos(saved_pos);

        // Parse init (optional statement)
        let init = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(Box::new(self.parse_for_init()?))
        };
        self.expect(Token::Semicolon)?;

        // Parse condition (optional expression)
        let condition = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect(Token::Semicolon)?;

        // Parse update (optional expression)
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

    /// Parse for loop initialization
    /// Note: WITHOUT consuming trailing semicolon (for loop context handles it)
    fn parse_for_init(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        if self.is_variable_decl_start() {
            // Parse variable decl in C++ style: [const] [shared|atomic|volatile] type name [= expr]
            let is_const = self.match_token(&Token::Const);
            let is_shared = self.match_token(&Token::Shared);
            let is_atomic = self.match_token(&Token::Atomic);
            let is_volatile = self.match_token(&Token::Volatile);

            let var_type = self.parse_type()?;
            let name = self.expect_identifier()?;

            let initializer = if self.match_token(&Token::Assign) {
                Some(self.parse_expression()?)
            } else {
                None
            };

            let mutability = if is_const {
                axle_ast::Mutability::Const
            } else {
                axle_ast::Mutability::Mutable
            };

            let decl = axle_ast::VariableDecl {
                name,
                var_type: Some(var_type),
                mutability,
                initializer,
                is_shared,
                is_atomic,
                is_volatile,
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

            // Optional comma or semicolon between match arms
            if !self.check(&Token::RBrace) {
                let _ = self.match_token(&Token::Comma) || self.match_token(&Token::Semicolon);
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
        self.expect(Token::Semicolon)?;
        Ok(Statement::new(StatementKind::Unset(var_name), start))
    }

    /// Parse throw statement
    fn parse_throw(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Throw)?;
        let expr = self.parse_expression()?;
        self.expect(Token::Semicolon)?;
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
    pub fn parse_pattern(&mut self) -> Result<axle_ast::Pattern, ParseError> {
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
                    Ok(axle_ast::Pattern::Variant { name, bindings })
                } else {
                    // Binding pattern: x
                    Ok(axle_ast::Pattern::Binding(name))
                }
            }
            Token::IntLiteral(v) => {
                self.advance();
                let expr = self.make_expr(axle_ast::ExpressionKind::IntLiteral(v), start);
                Ok(axle_ast::Pattern::Literal(expr))
            }
            Token::StringLiteral(s) => {
                let s = s.clone();
                self.advance();
                let expr = self.make_expr(axle_ast::ExpressionKind::StringLiteral(s), start);
                Ok(axle_ast::Pattern::Literal(expr))
            }
            Token::True => {
                self.advance();
                let expr = self.make_expr(axle_ast::ExpressionKind::BoolLiteral(true), start);
                Ok(axle_ast::Pattern::Literal(expr))
            }
            Token::False => {
                self.advance();
                let expr = self.make_expr(axle_ast::ExpressionKind::BoolLiteral(false), start);
                Ok(axle_ast::Pattern::Literal(expr))
            }
            Token::Null => {
                self.advance();
                let expr = self.make_expr(axle_ast::ExpressionKind::NullLiteral, start);
                Ok(axle_ast::Pattern::Literal(expr))
            }
            Token::Tilde => {
                self.advance();
                Ok(axle_ast::Pattern::Wildcard)
            }
            _ => Err(self.error(&format!("Expected pattern, got {:?}", self.peek()))),
        }
    }

    /// Parse variable declaration
    pub fn parse_variable_decl(&mut self) -> Result<axle_ast::VariableDecl, ParseError> {
        let _start = self.current_span();

        // Parse optional modifiers
        let is_const = self.match_token(&Token::Const);
        let is_shared = self.match_token(&Token::Shared);
        let is_atomic = self.match_token(&Token::Atomic);
        let is_volatile = self.match_token(&Token::Volatile);

        // Support both declaration orders:
        // 1. "Type name = value"  (standard C++ style)
        // 2. "name Type = value"  (alternative, for cases like "c Color = ...")
        let (name, mut var_type) = if matches!(self.peek(), Token::Identifier(_))
            && self.is_type_token_at(1)
        {
            // "name Type" order: variable name comes before type
            let var_name = self.expect_identifier()?;
            let ty = self.parse_type()?;
            (var_name, ty)
        } else {
            // "Type name" order: type comes before variable name
            let ty = self.parse_type()?;
            let var_name = self.expect_identifier()?;
            (var_name, ty)
        };

        // Handle C-style array declaration: int name[]
        while self.check(&Token::LBracket) {
            self.advance(); // consume [
            let _size = if !self.check(&Token::RBracket) {
                Some(self.parse_expression()?)
            } else {
                None
            };
            self.expect(Token::RBracket)?;
            var_type = axle_ast::AxleType::Array {
                element_type: Box::new(var_type),
                size: None,
            };
        }

        // Parse optional initializer
        let initializer = if self.match_token(&Token::Assign) {
            Some(self.parse_expression()?)
        } else {
            None
        };

        self.expect(Token::Semicolon)?;

        // Determine mutability: const = immutable, otherwise mutable
        let mutability = if is_const {
            axle_ast::Mutability::Const
        } else {
            axle_ast::Mutability::Mutable
        };

        Ok(axle_ast::VariableDecl {
            name,
            var_type: Some(var_type),
            initializer,
            mutability,
            is_shared,
            is_atomic,
            is_volatile,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_parse_if_statement() {
        use crate::Parser;
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
        let source = "if (x > 0) { i32 y = 1; } else { i32 y = 2; }";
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
        let source = "for (i32 i = 0; i < 10; i++) { }";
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
    fn test_parse_foreach_loop() {
        use crate::Parser;
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
        let source = "for (var item in items) { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_statement() {
            Ok(stmt) => {
                assert!(matches!(stmt.kind, StatementKind::ForEach { .. }));
            }
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_while_loop() {
        use crate::Parser;
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
        let source = "try { risky(); } catch (e: IOException) { }";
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
        use axle_ast::StatementKind;
        use axle_lexer::tokenize;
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
}
