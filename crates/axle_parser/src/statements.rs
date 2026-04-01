use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{Block, Statement};

impl Parser {
    /// Parse statement
    pub fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        Err(self.error("Not yet implemented"))
    }

    /// Parse block { statements }
    pub fn parse_block(&mut self) -> Result<Block, ParseError> {
        Err(self.error("Not yet implemented"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn test_parse_if_statement() {
        // TODO: Implement test
    }
}
