//! `struct Name { … }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{DeclarationKind, StructDecl};

impl Parser {
    /// Parse struct declaration: struct Name [implements Interface, ...] { field: type, ... }
    /// Also supports method declarations inside the struct body.
    pub(crate) fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;
        let implements = self.parse_implements_list()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            self.skip_doc_comments();
            let member_annotations = self.parse_annotations()?;

            match self.try_parse_method()? {
                Some(DeclarationKind::Function(method)) => methods.push(method),
                Some(_) => {}
                None => fields.push(self.parse_struct_field(member_annotations)?),
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Struct(StructDecl {
            name,
            fields,
            methods,
            generic_params,
            implements,
        }))
    }
}
