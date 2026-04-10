//! Core parser infrastructure and token navigation.
//!
//! This module provides the `Parser` struct which maintains parsing state (position, tokens, errors).
//! It is not responsible for syntax rules — those are implemented in specialized modules:
//! - `declarations` — top-level declarations (functions, structs, imports, etc.)
//! - `statements` — statement parsing (if, for, while, etc.)
//! - `expressions` — expression parsing with Pratt precedence climbing
//! - `types` — type annotation parsing
//!
//! Public methods are divided into:
//! - **Navigation**: `peek()`, `advance()`, `check()`, `match_token()` — token-level
//! - **Parsing entry points**: `parse_program()`, `parse_declaration()`, `parse_statement()`, `parse_expression()`, `parse_type()`
//! - **Helpers**: `expect()`, `error()`, `with_speculation()` — used by sub-modules
//!
//! Error recovery: uses error accumulation (no panic) and speculative backtracking via `with_speculation()`.

use crate::error::ParseError;
use axle_ast::{BinaryOp, Expression, ExpressionKind, MatchArm, NodeId, Program, Span};
use axle_ast::{SpannedToken, Token};

/// Core parser structure
pub struct Parser {
    tokens: Vec<SpannedToken>,
    pos: usize,
    errors: Vec<ParseError>,
    next_node_id: u32,
}

impl Parser {
    /// Convert token to binary operator with proper error handling (with span).
    /// Internal method called from expressions.rs to ensure error spans are preserved.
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
            Token::DotDot => Ok(BinaryOp::Range),
            Token::DotDotEq => Ok(BinaryOp::RangeInclusive),
            _ => Err(self.error(&format!("Not a binary operator: {:?}", token))),
        }
    }

    pub fn new(tokens: Vec<SpannedToken>) -> Self {
        Self {
            tokens,
            pos: 0,
            errors: vec![],
            next_node_id: 0,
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
    /// Returns `Token::Eof` if the offset extends past the end.
    pub(crate) fn peek_ahead(&self, offset: usize) -> Token {
        let idx = self.pos + offset;
        if idx >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[idx].token.clone()
        }
    }

    /// Consume and return current token
    pub(crate) fn advance(&mut self) -> SpannedToken {
        // Explicit bounds check before accessing array to prevent panic
        if self.pos < self.tokens.len() {
            let token = self.tokens[self.pos].clone();
            self.pos += 1;
            token
        } else {
            // If we've exhausted the token stream, return synthetic EOF with dummy span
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

    /// Check if current token is any identifier (without consuming)
    pub(crate) fn check_identifier(&self) -> bool {
        matches!(self.peek(), Token::Identifier(_))
    }

    /// Match token and consume if matches
    pub(crate) fn match_token(&mut self, expected: &Token) -> bool {
        if self.check(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    /// Expect specific token or error
    pub fn expect(&mut self, expected: Token) -> Result<SpannedToken, ParseError> {
        if self.check(&expected) {
            Ok(self.advance())
        } else {
            Err(ParseError::new(
                format!("Expected {:?}, got {:?}", expected, self.peek()),
                self.current_span(),
            ))
        }
    }

    /// Expect identifier token
    pub fn expect_identifier(&mut self) -> Result<String, ParseError> {
        match &self.peek() {
            Token::Identifier(name) => {
                let name = name.clone();
                self.advance();
                Ok(name)
            }
            // Allow certain keywords to be used as identifiers
            Token::Shared => {
                self.advance();
                Ok("shared".to_string())
            }
            Token::Ptr => {
                self.advance();
                Ok("ptr".to_string())
            }
            Token::Volatile => {
                self.advance();
                Ok("volatile".to_string())
            }
            Token::New => {
                self.advance();
                Ok("new".to_string())
            }
            Token::This => {
                self.advance();
                Ok("this".to_string())
            }
            _ => Err(ParseError::new(
                format!("Expected identifier, got {:?}", self.peek()),
                self.current_span(),
            )),
        }
    }

    /// Expect specific identifier value
    pub fn expect_identifier_value(&mut self, expected: &str) -> Result<String, ParseError> {
        match &self.peek() {
            Token::Identifier(name) if name == expected => {
                let name = name.clone();
                self.advance();
                Ok(name)
            }
            Token::Identifier(name) => Err(ParseError::new(
                format!("Expected identifier '{}', got '{}'", expected, name),
                self.current_span(),
            )),
            _ => Err(ParseError::new(
                format!("Expected identifier '{}', got {:?}", expected, self.peek()),
                self.current_span(),
            )),
        }
    }

    // === Utilities ===

    /// Generate next NodeId
    pub fn next_id(&mut self) -> NodeId {
        let id = NodeId::new(self.next_node_id);
        self.next_node_id += 1;
        id
    }

    /// Current token span
    pub fn current_span(&self) -> Span {
        if self.is_at_end() {
            self.tokens.last().map(|t| t.span).unwrap_or(Span::dummy())
        } else {
            self.tokens[self.pos].span
        }
    }

    /// Previous token span
    pub fn previous_span(&self) -> Span {
        if self.pos == 0 {
            Span::dummy()
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    /// Check if at end of tokens
    pub fn is_at_end(&self) -> bool {
        self.peek() == Token::Eof
    }

    /// Error helper
    pub fn error(&self, message: &str) -> ParseError {
        ParseError::new(message, self.current_span())
    }

    /// Error with hint
    pub fn error_hint(&self, message: &str, hint: &str) -> ParseError {
        ParseError::with_hint(message, self.current_span(), hint)
    }

    /// Collect errors
    pub fn add_error(&mut self, error: ParseError) {
        self.errors.push(error);
    }

    /// Get collected errors
    pub fn take_errors(&mut self) -> Vec<ParseError> {
        std::mem::take(&mut self.errors)
    }

    /// Synchronize after error (skip to statement boundary)
    pub(crate) fn synchronize(&mut self) {
        self.advance();

        while !self.is_at_end() {
            if matches!(
                self.peek(),
                Token::Fn
                    | Token::Const
                    | Token::Let
                    | Token::Class
                    | Token::If
                    | Token::For
                    | Token::While
                    | Token::Return
            ) {
                return;
            }
            self.advance();
        }
    }

    /// Skip all leading doc comments
    pub(crate) fn skip_doc_comments(&mut self) {
        while matches!(self.peek(), Token::DocComment(_)) {
            self.advance();
        }
    }

    /// Create expression helper
    pub(crate) fn make_expr(&self, kind: ExpressionKind, span: Span) -> Expression {
        Expression::new(kind, span)
    }

    /// Get current position (for lookahead backtracking)
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// Set position (for lookahead backtracking)
    pub(crate) fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    /// Get token at position
    pub(crate) fn token_at(&self, pos: usize) -> Token {
        if pos >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[pos].token.clone()
        }
    }

    /// Atomically attempt a speculative parse. On failure, rolls back position and errors.
    /// On success, keeps all changes (position and any accumulated errors).
    /// Usage: `self.with_speculation(|p| p.try_parse_foo())?`
    pub(crate) fn with_speculation<F, T>(&mut self, f: F) -> Result<T, ParseError>
    where
        F: FnOnce(&mut Self) -> Result<T, ParseError>,
    {
        let saved_pos = self.pos;
        let saved_error_count = self.errors.len();

        match f(self) {
            Ok(result) => Ok(result),
            Err(e) => {
                // Rollback: restore position and discard speculation errors
                self.pos = saved_pos;
                self.errors.truncate(saved_error_count);
                Err(e)
            }
        }
    }

    /// Get token count
    pub(crate) fn token_count(&self) -> usize {
        self.tokens.len()
    }

    /// Parse the interior of a `match` body (after `{` has been consumed).
    ///
    /// `require_separator` controls whether a `,` or `;` between arms is mandatory
    /// (match statement) or merely optional (match expression).
    pub(crate) fn parse_match_arms(
        &mut self,
        require_separator: bool,
    ) -> Result<Vec<MatchArm>, ParseError> {
        let mut arms = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let arm_start = self.current_span();
            let pattern = self.parse_pattern()?;
            self.expect(Token::FatArrow)?;
            let body = self.parse_expression()?;

            if !self.check(&Token::RBrace) {
                let has_sep =
                    self.match_token(&Token::Comma) || self.match_token(&Token::Semicolon);
                if require_separator && !has_sep {
                    return Err(self.error("Expected ',' or ';' between match arms"));
                }
            }

            arms.push(MatchArm { pattern, body, span: arm_start });
        }

        Ok(arms)
    }

    /// Parse entire program
    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let start = self.current_span();
        let mut declarations = vec![];

        // Skip any leading doc comments
        self.skip_doc_comments();

        while !self.is_at_end() {
            // Skip any doc comments before declarations
            self.skip_doc_comments();

            match self.parse_declaration() {
                Ok(decl) => declarations.push(decl),
                Err(e) => {
                    self.add_error(e);
                    self.synchronize();
                    // Skip any doc comments after error recovery
                    self.skip_doc_comments();
                }
            }
        }

        let span = start.merge(self.previous_span());
        Ok(Program::new(declarations, span))
    }
}

impl Parser {
    /// Check if current token can start a variable declaration.
    /// Rule: let keyword, const/shared/volatile keyword, OR type_token followed by identifier
    pub fn is_variable_decl_start(&self) -> bool {
        match self.peek() {
            Token::Let | Token::Const | Token::Shared | Token::Volatile => true,
            ref t if Self::is_type_token(t) => {
                matches!(self.peek_ahead(1), Token::Identifier(_))
            }
            Token::Identifier(_) => {
                // Could be plain identifier (var name) or generic type (Type<T> name)
                match self.peek_ahead(1) {
                    Token::Identifier(_) => true, // Type Name
                    Token::Less => true,          // Type<...> Name (generic)
                    _ => false,
                }
            }
            Token::Ptr => true, // ptr<T> name
            _ => false,
        }
    }

    /// Check if token is a primitive type keyword
    // INVARIANT: this list must match all primitive type arms in types.rs::parse_base_type
    /// Check if token is a primitive type keyword or type wrapper.
    /// Includes: primitives (i8..i64, f32, f64, boolean, char, string, void), Auto (type inference), and Ptr (pointer wrapper).
    pub fn is_type_token(t: &Token) -> bool {
        matches!(
            t,
            Token::TypeI8
                | Token::TypeI16
                | Token::TypeI32
                | Token::TypeI64
                | Token::TypeF32
                | Token::TypeF64
                | Token::TypeBoolean
                | Token::TypeChar
                | Token::TypeString
                | Token::Void
                | Token::Auto
                | Token::Ptr
        )
    }

    /// Check if the token at offset positions ahead is a type token
    pub fn is_type_token_at(&self, offset: usize) -> bool {
        Self::is_type_token(&self.peek_ahead(offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::{
        compound_to_binary_op, infix_binding_power, postfix_binding_power, prefix_binding_power,
    };

    #[test]
    fn test_parser_creation() {
        let tokens = vec![];
        let parser = Parser::new(tokens);
        assert_eq!(parser.pos, 0);
        assert_eq!(parser.errors.len(), 0);
    }

    #[test]
    fn test_simple_parser() {
        let parser = Parser::new(vec![]);
        assert_eq!(parser.pos(), 0);
    }

    #[test]
    fn test_parser_with_token() {
        use axle_ast::Token;
        let spanned = SpannedToken {
            token: Token::IntLiteral(42),
            span: Span::new(0, 2),
        };
        let parser = Parser::new(vec![spanned]);
        assert_eq!(parser.pos(), 0);
    }

    #[test]
    fn test_parse_int_literal() {
        use axle_ast::Token;

        let tokens = vec![
            SpannedToken::new(Token::IntLiteral(42), Span::new(0, 2)),
            SpannedToken::new(Token::Eof, Span::new(2, 2)),
        ];

        let mut parser = Parser::new(tokens);
        match parser.parse_expression() {
            Ok(expr) => {
                assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
            }
            Err(e) => {
                panic!("Parse error: {:?}", e);
            }
        }
    }

    #[test]
    fn test_binding_power_assignment() {
        assert_eq!(infix_binding_power(&Token::Assign), Some((2, 1)));
    }

    #[test]
    fn test_binding_power_add() {
        assert_eq!(infix_binding_power(&Token::Plus), Some((21, 22)));
    }

    #[test]
    fn test_binding_power_multiply() {
        assert_eq!(infix_binding_power(&Token::Star), Some((23, 24)));
    }

    #[test]
    fn test_binding_power_or() {
        assert_eq!(infix_binding_power(&Token::Or), Some((5, 6)));
    }

    #[test]
    fn test_prefix_binding_power() {
        assert_eq!(prefix_binding_power(&Token::Minus), Some(27));
        assert_eq!(prefix_binding_power(&Token::Not), Some(27));
    }

    #[test]
    fn test_postfix_binding_power() {
        assert_eq!(postfix_binding_power(&Token::PlusPlus), Some(28));
        assert_eq!(postfix_binding_power(&Token::Dot), Some(29));
    }

    #[test]
    fn test_token_to_binary_op_with_span() {
        let parser = Parser::new(vec![]);
        assert_eq!(
            parser.token_to_binary_op_with_span(&Token::Plus).unwrap(),
            BinaryOp::Add
        );
        assert_eq!(
            parser.token_to_binary_op_with_span(&Token::Star).unwrap(),
            BinaryOp::Mul
        );
        assert_eq!(
            parser.token_to_binary_op_with_span(&Token::EqEq).unwrap(),
            BinaryOp::Eq
        );
    }

    #[test]
    fn test_compound_to_binary_op() {
        assert_eq!(
            compound_to_binary_op(&Token::PlusAssign).unwrap(),
            BinaryOp::Add
        );
        assert_eq!(
            compound_to_binary_op(&Token::StarAssign).unwrap(),
            BinaryOp::Mul
        );
    }

    // ============================================================================
    // ATOMIC TYPE AND VISIBILITY TESTS
    // ============================================================================

    #[test]
    fn test_atomic_type_parsing_i32() {
        use axle_ast::Token;

        let source = "atomic<i32>";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_type() {
            Ok(ty) => {
                // Verify atomic is parsed as a generic type
                assert!(format!("{:?}", ty).contains("atomic"));
            }
            Err(e) => panic!("Type parse error: {:?}", e),
        }
    }

    #[test]
    fn test_atomic_type_parsing_i64() {
        let source = "atomic<i64>";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_type() {
            Ok(ty) => {
                assert!(format!("{:?}", ty).contains("atomic"));
            }
            Err(e) => panic!("Type parse error: {:?}", e),
        }
    }

    #[test]
    fn test_atomic_type_parsing_boolean() {
        let source = "atomic<boolean>";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_type() {
            Ok(ty) => {
                assert!(format!("{:?}", ty).contains("atomic"));
            }
            Err(e) => panic!("Type parse error: {:?}", e),
        }
    }

    #[test]
    fn test_atomic_type_parsing_string() {
        let source = "atomic<string>";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_type() {
            Ok(ty) => {
                assert!(format!("{:?}", ty).contains("atomic"));
            }
            Err(e) => panic!("Type parse error: {:?}", e),
        }
    }

    #[test]
    fn test_visibility_public_identifier() {
        let source = "public";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        assert_eq!(tokens.len(), 2); // public + EOF
        assert!(matches!(tokens[0].token, Token::Public));
    }

    #[test]
    fn test_visibility_private_identifier() {
        let source = "private";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        assert_eq!(tokens.len(), 2); // private + EOF
        assert!(matches!(tokens[0].token, Token::Private));
    }

    #[test]
    fn test_visibility_protected_identifier() {
        let source = "protected";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        assert_eq!(tokens.len(), 2); // protected + EOF
        assert!(matches!(tokens[0].token, Token::Protected));
    }

    #[test]
    fn test_const_volatile_keywords() {
        let source = "const volatile";
        let tokens = axle_ast::tokenize(source).expect("Tokenize failed");
        assert_eq!(tokens.len(), 3); // const + volatile + EOF
        assert!(matches!(tokens[0].token, Token::Const));
        assert!(matches!(tokens[1].token, Token::Volatile));
    }
}
