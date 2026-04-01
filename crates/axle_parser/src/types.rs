use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::AxleType;

impl Parser {
    /// Parse type annotation
    pub fn parse_type(&mut self) -> Result<AxleType, ParseError> {
        Err(self.error("Not yet implemented"))
    }

    /// Parse base type (primitives or named)
    pub fn parse_base_type(&mut self) -> Result<AxleType, ParseError> {
        Err(self.error("Not yet implemented"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn test_parse_primitive_type() {
        // TODO: Implement test
    }
}
