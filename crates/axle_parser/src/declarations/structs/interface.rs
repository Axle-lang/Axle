//! `interface Name { method signatures }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{DeclarationKind, InterfaceDecl, InterfaceMethod};

impl Parser {
    /// Parse interface declaration: interface Name { method(params) : type; ... }
    pub(crate) fn parse_interface_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Interface)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LBrace)?;
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each method
            self.skip_doc_comments();
            let _member_annotations = self.parse_annotations()?;

            let method_start = self.current_span();

            // Parse method: name(params) : type
            let method_name = self.expect_identifier()?;

            self.expect(Token::LParen)?;
            let params = self.parse_parameter_list()?;
            self.expect(Token::RParen)?;

            self.expect(Token::Colon)?;
            let return_type = self.parse_type()?;

            let throws = if self.match_token(&Token::Throws) {
                self.parse_exception_list()?
            } else {
                vec![]
            };

            self.expect(Token::Semicolon)?;

            methods.push(InterfaceMethod {
                name: method_name,
                params,
                return_type,
                throws,
                span: method_start,
            });
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Interface(InterfaceDecl {
            name,
            methods,
            generic_params,
        }))
    }
}
