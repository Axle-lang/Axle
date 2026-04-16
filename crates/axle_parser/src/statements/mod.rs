//! Statement parsing — control flow, loops, exception handling, and variable declarations.
//!
//! This module provides parsing for:
//! - Control flow: if/else, switch, match
//! - Loops: for, while, do-while, for-of/for-in
//! - Exception handling: try-catch, try-with-resources, throw
//! - Other: return, defer, unset, free, synchronized, super call
//! - Variable declarations (delegated to variables submodule)
//!
//! Entry point is `Parser::parse_statement()` which dispatches to specialized parsers.

pub(crate) mod variables;

use crate::error::ParseError;
use crate::messages::{
    ERR_EXPECTED_CASE_OR_DEFAULT, ERR_EXPECTED_FOR_PATTERN, ERR_EXPECTED_OF_OR_IN,
    ERR_FOR_PATTERN_EXPECTED_CLOSE, ERR_TRY_MUST_HAVE_CATCH,
};
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{
    Block, CatchClause, ForPattern, ResourceDecl, Span, Statement, StatementKind, SwitchCase,
};

impl Parser {
    /// Parse statement - dispatcher
    pub fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();

        match self.peek() {
            Token::LBrace => {
                let block = self.parse_block()?;
                Ok(self.make_stmt(StatementKind::Block(Box::new(block)), start.merge(self.previous_span())))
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
                Ok(self.make_stmt(StatementKind::Break, start.merge(self.previous_span())))
            }
            Token::Continue => {
                self.advance();
                self.match_token(&Token::Semicolon);
                Ok(self.make_stmt(StatementKind::Continue, start.merge(self.previous_span())))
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
                Ok(self.make_stmt(StatementKind::SuperCall { args }, start.merge(self.previous_span())))
            }
            _ if self.is_variable_decl_start() => {
                let decl = self.parse_variable_decl()?;
                Ok(self.make_stmt(StatementKind::VariableDecl(decl), start.merge(self.previous_span())))
            }
            Token::Fn
            | Token::Class
            | Token::Struct
            | Token::Interface
            | Token::Enum
            | Token::TypeAlias => {
                let decl = self.parse_declaration()?;
                Ok(self.make_stmt(StatementKind::Declaration(decl), start.merge(self.previous_span())))
            }
            _ => {
                let expr = self.parse_expression()?;
                self.match_token(&Token::Semicolon);
                Ok(self.make_stmt(StatementKind::Expression(expr), start.merge(self.previous_span())))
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
        Ok(Block::new(statements, start.merge(self.previous_span())))
    }

    /// Parse if statement
    fn parse_if(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::If)?;
        // Parentheses around condition are optional: `if (cond) {` and `if cond {` both work.
        let has_paren = self.match_token(&Token::LParen);
        let condition = self.parse_expression()?;
        if has_paren {
            self.expect(Token::RParen)?;
        }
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

        Ok(self.make_stmt(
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
            if let Ok(stmt) = self.with_speculation(|p| p.try_parse_for_of_or_in_simple(start)) {
                return Ok(stmt);
            }
        }

        // Try: for (type pattern of/in expr) or for (pattern of/in expr) or classic for
        // Parentheses are optional for the classic form: `for i = 0; i < 10; i = i + 1 {`
        let has_paren = self.match_token(&Token::LParen);

        if has_paren {
            // Try pattern without type first (e.g., for ([x, y] of pairs) or for (n of nums))
            if self.check(&Token::LBracket) || self.check(&Token::LParen) || self.check_identifier() {
                if let Ok(stmt) = self.with_speculation(|p| p.try_parse_for_of_or_in_untyped(start)) {
                    return Ok(stmt);
                }
            }

            // Try type + pattern (e.g., for (i64 x of nums))
            if self.is_variable_decl_start() {
                if let Ok(stmt) = self.with_speculation(|p| p.try_parse_for_of_or_in_typed(start)) {
                    return Ok(stmt);
                }
            }
        } else {
            // No paren: only classic for is possible here
        }

        // Classic for loop: init; cond; update (paren already consumed if present)
        self.parse_for_classic(start, has_paren)
    }

    /// Parse: for pattern of/in expression { body }
    /// Called only when we've already determined pattern is next
    fn try_parse_for_of_or_in_simple(&mut self, start: Span) -> Result<Statement, ParseError> {
        let pattern = self.try_parse_for_pattern()?;
        self.finish_for_of_or_in(start, pattern, false)
    }

    /// Parse: for (pattern of/in expression) { body }
    /// No type annotation, just pattern directly
    /// Assumes opening paren already consumed
    fn try_parse_for_of_or_in_untyped(&mut self, start: Span) -> Result<Statement, ParseError> {
        let pattern = self.try_parse_for_pattern()?;
        self.finish_for_of_or_in(start, pattern, true)
    }

    /// Parse: for (type pattern of/in expression) { body }
    /// Assumes opening paren already consumed
    fn try_parse_for_of_or_in_typed(&mut self, start: Span) -> Result<Statement, ParseError> {
        self.parse_type()?; // Parse and discard type (used for lookahead only)
        let pattern = self.try_parse_for_pattern()?;
        self.finish_for_of_or_in(start, pattern, true)
    }

    /// Shared finisher for for-of/in parsing after pattern is available.
    /// Handles: of/in keyword check, iterable expression, optional RParen, body block.
    /// `consume_rparen`: if true, expect and consume `)` after the iterable.
    fn finish_for_of_or_in(
        &mut self,
        start: Span,
        pattern: ForPattern,
        consume_rparen: bool,
    ) -> Result<Statement, ParseError> {
        if !self.check(&Token::Of) && !self.check(&Token::In) {
            return Err(self.error(ERR_EXPECTED_OF_OR_IN));
        }
        let is_of = self.match_token(&Token::Of);
        if !is_of {
            self.expect(Token::In)?;
        }
        let iterable = self.parse_expression()?;
        if consume_rparen {
            self.expect(Token::RParen)?;
        }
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
        Ok(self.make_stmt(kind, start.merge(self.previous_span())))
    }

    /// Parse classic C-style for loop: for (init; cond; update) { body }
    /// `has_paren` indicates whether an opening `(` was already consumed.
    fn parse_for_classic(&mut self, start: Span, has_paren: bool) -> Result<Statement, ParseError> {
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

        let update = if has_paren && self.check(&Token::RParen) {
            None
        } else if !has_paren && self.check(&Token::LBrace) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        if has_paren {
            self.expect(Token::RParen)?;
        }
        let body = self.parse_block()?;

        Ok(self.make_stmt(
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            },
            start,
        ))
    }

    /// Try to parse a for pattern (identifier or destructured list).
    fn try_parse_for_pattern(&mut self) -> Result<ForPattern, ParseError> {
        if self.check(&Token::LBracket) {
            // Destructuring with brackets: [x, y, z]
            let names = self.parse_identifier_list_delimited(Token::LBracket, Token::RBracket)?;
            Ok(ForPattern::Destructure(names))
        } else if self.check(&Token::LParen) {
            // Destructuring with parens: (x, y, z)
            let names = self.parse_identifier_list_delimited(Token::LParen, Token::RParen)?;
            Ok(ForPattern::Destructure(names))
        } else if let Token::Identifier(name) = &self.peek() {
            // Simple identifier: x or item
            let name = name.clone();
            self.advance();
            Ok(ForPattern::Identifier(name))
        } else {
            Err(self.error(ERR_EXPECTED_FOR_PATTERN))
        }
    }

    /// Parse a comma-separated list of identifiers enclosed in `open`…`close` tokens.
    /// Consumes the opening delimiter before calling.
    fn parse_identifier_list_delimited(
        &mut self,
        open: Token,
        close: Token,
    ) -> Result<Vec<String>, ParseError> {
        self.expect(open)?;
        let mut names = vec![];
        loop {
            if let Token::Identifier(name) = &self.peek() {
                names.push(name.clone());
                self.advance();
            } else {
                return Err(self.error(ERR_FOR_PATTERN_EXPECTED_CLOSE));
            }
            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        self.expect(close)?;
        Ok(names)
    }

    /// Parse for loop initialization
    /// Note: WITHOUT consuming trailing semicolon (for loop context handles it)
    fn parse_for_init(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        if self.is_variable_decl_start() {
            let decl = self.parse_variable_decl_inner()?;
            Ok(self.make_stmt(StatementKind::VariableDecl(decl), start.merge(self.previous_span())))
        } else {
            let expr = self.parse_expression()?;
            Ok(self.make_stmt(StatementKind::Expression(expr), start.merge(self.previous_span())))
        }
    }

    /// Parse while loop
    fn parse_while(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::While)?;
        // Parentheses around condition are optional.
        let has_paren = self.match_token(&Token::LParen);
        let condition = self.parse_expression()?;
        if has_paren {
            self.expect(Token::RParen)?;
        }
        let body = self.parse_block()?;

        Ok(self.make_stmt(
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
        // Parentheses around condition are optional.
        let has_paren = self.match_token(&Token::LParen);
        let condition = self.parse_expression()?;
        if has_paren {
            self.expect(Token::RParen)?;
        }
        self.expect(Token::Semicolon)?;

        Ok(self.make_stmt(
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
                return Err(self.error(ERR_EXPECTED_CASE_OR_DEFAULT));
            }
        }

        self.expect(Token::RBrace)?;

        Ok(self.make_stmt(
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
        let arms = self.parse_match_arms(true)?;
        self.expect(Token::RBrace)?;

        let span = start.merge(self.previous_span());
        let match_expr = self.make_expr(
            axle_ast::ExpressionKind::Match {
                value: Box::new(value),
                arms,
            },
            span,
        );
        Ok(self.make_stmt(StatementKind::Expression(match_expr), span))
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
        Ok(self.make_stmt(StatementKind::Return(expr), start.merge(self.previous_span())))
    }

    /// Parse defer statement
    fn parse_defer(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Defer)?;

        // Can be either a single statement or a block
        let stmt = if self.check(&Token::LBrace) {
            let block = self.parse_block()?;
            // Wrap block in a Block statement
            Box::new(self.make_stmt(StatementKind::Block(Box::new(block)), start.merge(self.previous_span())))
        } else {
            Box::new(self.parse_statement()?)
        };

        Ok(self.make_stmt(StatementKind::Defer(stmt), start.merge(self.previous_span())))
    }

    /// Parse unset statement
    fn parse_unset(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Unset)?;
        let var_name = self.expect_identifier()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(self.make_stmt(StatementKind::Unset(var_name), start.merge(self.previous_span())))
    }

    /// Parse throw statement
    fn parse_throw(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Throw)?;
        let expr = self.parse_expression()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(self.make_stmt(StatementKind::Throw(expr), start.merge(self.previous_span())))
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

            return Ok(self.make_stmt(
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
            return Err(self.error(ERR_TRY_MUST_HAVE_CATCH));
        }

        Ok(self.make_stmt(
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

        Ok(self.make_stmt(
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

        Ok(self.make_stmt(StatementKind::Free(expr), start.merge(self.previous_span())))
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
