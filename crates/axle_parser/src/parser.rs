use crate::error::ParseError;
use axle_ast::{BinaryOp, NodeId, Span};
use axle_lexer::{SpannedToken, Token};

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
    pub fn peek(&self) -> Token {
        if self.pos >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[self.pos].token.clone()
        }
    }

    /// Lookahead at the token `offset` positions ahead.
    /// Returns `Token::Eof` if the offset extends past the end.
    pub fn peek_ahead(&self, offset: usize) -> Token {
        let idx = self.pos + offset;
        if idx >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[idx].token.clone()
        }
    }

    /// Consume and return current token
    pub fn advance(&mut self) -> SpannedToken {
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
    pub fn check(&self, expected: &Token) -> bool {
        std::mem::discriminant(&self.peek()) == std::mem::discriminant(expected)
    }

    /// Check if current token is any identifier (without consuming)
    pub fn check_identifier(&self) -> bool {
        matches!(self.peek(), Token::Identifier(_))
    }

    /// Match token and consume if matches
    pub fn match_token(&mut self, expected: &Token) -> bool {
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
            Token::Atomic => {
                self.advance();
                Ok("atomic".to_string())
            }
            Token::Volatile => {
                self.advance();
                Ok("volatile".to_string())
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
    pub fn synchronize(&mut self) {
        self.advance();

        while !self.is_at_end() {
            if matches!(
                self.peek(),
                Token::Function
                    | Token::Const
                    | Token::Struct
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

    /// Synchronize to closing brace
    pub fn synchronize_to_rbrace(&mut self) {
        let mut depth = 1;
        while !self.is_at_end() && depth > 0 {
            match self.peek() {
                Token::LBrace => depth += 1,
                Token::RBrace => depth -= 1,
                _ => {}
            }
            if depth > 0 {
                self.advance();
            }
        }
        if self.check(&Token::RBrace) {
            self.advance();
        }
    }

    /// Skip all leading doc comments
    pub fn skip_doc_comments(&mut self) {
        while matches!(self.peek(), Token::DocComment(_)) {
            self.advance();
        }
    }

    /// Create expression helper
    pub fn make_expr(
        &self,
        kind: axle_ast::ExpressionKind,
        span: axle_ast::Span,
    ) -> axle_ast::Expression {
        axle_ast::Expression::new(kind, span)
    }

    /// Get current position (for lookahead backtracking)
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Set position (for lookahead backtracking)
    pub fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    /// Get token at position
    pub fn token_at(&self, pos: usize) -> Token {
        if pos >= self.tokens.len() {
            Token::Eof
        } else {
            self.tokens[pos].token.clone()
        }
    }

    /// Get token count
    pub fn token_count(&self) -> usize {
        self.tokens.len()
    }

    /// Parse C-style array suffix: type[] or type[size]
    /// Consumes [size] and returns updated type with Array wrapper
    pub fn parse_array_suffix(&mut self, mut base_type: axle_ast::AxleType) -> Result<axle_ast::AxleType, ParseError> {
        while self.check(&Token::LBracket) {
            self.advance();
            let size = if !self.check(&Token::RBracket) {
                let size_expr = self.parse_expression()?;
                match &size_expr.kind {
                    axle_ast::ExpressionKind::IntLiteral(n) => u64::try_from(*n)
                        .map_err(|_| self.error("Array size must be non-negative"))?,
                    _ => {
                        return Err(self.error("Array size must be an integer literal, not a computed expression"));
                    }
                }
            } else {
                0 // Marker for unsized array
            };
            self.expect(Token::RBracket)?;
            base_type = axle_ast::AxleType::Array {
                element_type: Box::new(base_type),
                size: if size > 0 { Some(size) } else { None },
            };
        }
        Ok(base_type)
    }

    /// Parse entire program
    pub fn parse_program(&mut self) -> Result<axle_ast::Program, ParseError> {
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
        Ok(axle_ast::Program::new(declarations, span))
    }
}

// === Operator Binding Powers ===

/// Get infix operator binding power (left_bp, right_bp)
pub fn infix_binding_power(op: &Token) -> Option<(u8, u8)> {
    match op {
        Token::Assign
        | Token::PlusAssign
        | Token::MinusAssign
        | Token::StarAssign
        | Token::SlashAssign
        | Token::PercentAssign => Some((2, 1)),
        Token::Question => Some((4, 3)),
        Token::Or => Some((5, 6)),
        Token::And => Some((7, 8)),
        Token::Pipe => Some((9, 10)),
        Token::Caret => Some((11, 12)),
        Token::Ampersand => Some((13, 14)),
        Token::EqEq | Token::NotEq => Some((15, 16)),
        Token::Less | Token::LessEq | Token::Greater | Token::GreaterEq | Token::Is => {
            Some((17, 18))
        }
        Token::ShiftLeft | Token::ShiftRight => Some((19, 20)),
        Token::DotDot => Some((19, 20)), // Range operator (same precedence as shifts)
        Token::Plus | Token::Minus => Some((21, 22)),
        Token::Star | Token::Slash | Token::Percent => Some((23, 24)),
        Token::As => Some((25, 26)),
        _ => None,
    }
}

/// Get prefix operator binding power
pub fn prefix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::Minus | Token::Not | Token::Tilde | Token::Star | Token::Ampersand => Some(27),
        Token::PlusPlus | Token::MinusMinus => Some(27),
        _ => None,
    }
}

/// Get postfix operator binding power
pub fn postfix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::PlusPlus | Token::MinusMinus => Some(28),
        Token::Dot | Token::SafeNav | Token::LBracket | Token::LParen | Token::ColonColon => {
            Some(29)
        }
        _ => None,
    }
}

// === Token to Operator Conversion ===

/// Convert compound assignment token to BinaryOp, or error if not a compound op
pub fn compound_to_binary_op(token: &Token) -> Result<BinaryOp, ParseError> {
    match token {
        Token::PlusAssign => Ok(BinaryOp::Add),
        Token::MinusAssign => Ok(BinaryOp::Sub),
        Token::StarAssign => Ok(BinaryOp::Mul),
        Token::SlashAssign => Ok(BinaryOp::Div),
        Token::PercentAssign => Ok(BinaryOp::Mod),
        _ => Err(ParseError::new(
            format!("Not a compound assignment operator: {:?}", token),
            Span::dummy(),
        )),
    }
}

impl Parser {
    /// Check if current token can start a variable declaration.
    /// Rule: const/shared/atomic/volatile keyword, OR type_token followed by identifier
    pub fn is_variable_decl_start(&self) -> bool {
        match self.peek() {
            Token::Const | Token::Shared | Token::Atomic | Token::Volatile => true,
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
                | Token::TypeBool
                | Token::TypeChar
                | Token::TypeString
                | Token::Void
                | Token::Auto
                // Java-style aliases
                | Token::TypeInt
                | Token::TypeShort
                | Token::TypeLong
                | Token::TypeFloat
                | Token::TypeDouble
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
        use axle_lexer::Token;
        let spanned = SpannedToken {
            token: Token::IntLiteral(42),
            span: Span::new(0, 2),
        };
        let parser = Parser::new(vec![spanned]);
        assert_eq!(parser.pos(), 0);
    }

    #[test]
    fn test_parse_int_literal() {
        use axle_lexer::Token;

        let tokens = vec![
            SpannedToken::new(Token::IntLiteral(42), Span::new(0, 2)),
            SpannedToken::new(Token::Eof, Span::new(2, 2)),
        ];

        let mut parser = Parser::new(tokens);
        match parser.parse_expression() {
            Ok(expr) => {
                assert!(matches!(
                    expr.kind,
                    axle_ast::ExpressionKind::IntLiteral(42)
                ));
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
}
