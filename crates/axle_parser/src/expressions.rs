use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Expression;

impl Parser {
    /// Parse expression
    pub fn parse_expression(&mut self) -> Result<Expression, ParseError> {
        self.parse_expression_bp(0)
    }

    /// Parse expression with binding power (Pratt parser)
    pub fn parse_expression_bp(&mut self, _min_bp: u8) -> Result<Expression, ParseError> {
        Err(self.error("Not yet implemented"))
    }

    /// Parse prefix expression (atom + unary)
    pub fn parse_prefix(&mut self) -> Result<Expression, ParseError> {
        Err(self.error("Not yet implemented"))
    }

    /// Parse postfix operators
    pub fn parse_postfix(&mut self, _expr: Expression) -> Result<Expression, ParseError> {
        Err(self.error("Not yet implemented"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn test_parse_integer_literal() {
        // TODO: Implement test
    }
}
