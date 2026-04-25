//! `type Alias = ExistingType;` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{DeclarationKind, TypeAliasDecl};

impl Parser {
    pub(crate) fn parse_type_alias(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::TypeAlias)?;
        let name = self.expect_identifier()?;
        self.expect(Token::Assign)?;
        let target = self.parse_type()?;
        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::TypeAlias(TypeAliasDecl { name, target }))
    }
}
