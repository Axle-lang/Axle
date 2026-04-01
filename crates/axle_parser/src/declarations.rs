use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Declaration;

impl Parser {
    /// Parse top-level declaration
    pub fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
        Err(self.error("Not yet implemented"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn test_parse_function_decl() {
        // TODO: Implement test
    }
}
