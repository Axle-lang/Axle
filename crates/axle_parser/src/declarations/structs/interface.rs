//! `interface Name { method signatures }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, InterfaceDecl, InterfaceMethod};
use axle_lexer::Token;

impl Parser {
    /// Parse interface declaration: interface Name { method(params) : type; ... }
    pub(crate) fn parse_interface_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Interface)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        // Optional parent interfaces: `interface X extends A, B { ... }`
        // mirrors the convention. Interface-to-interface inheritance is parsed
        // for forward-compat; sema records the parent list on the
        // HIR but doesn't yet propagate method signatures.
        let extends = if self.match_token(&Token::Extends) {
            let mut list = vec![self.parse_type()?];
            while self.match_token(&Token::Comma) {
                list.push(self.parse_type()?);
            }
            list
        } else {
            vec![]
        };

        self.expect(Token::LBrace)?;
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per signature: a malformed one is recorded and the
            // body resyncs to the next member, so one stray token never
            // discards the whole interface. See `parse_class_body`.
            match self.parse_interface_method() {
                Ok(method) => methods.push(method),
                Err(e) => {
                    self.add_error(e);
                    self.synchronize_in_type_body();
                }
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Interface(InterfaceDecl {
            name,
            methods,
            generic_params,
            extends,
        }))
    }

    /// Parse one interface method signature: `name(params) : type [! E…];`.
    fn parse_interface_method(&mut self) -> Result<InterfaceMethod, ParseError> {
        // Skip doc comments and parse annotations before each method.
        self.skip_doc_comments();
        let _member_annotations = self.parse_annotations()?;

        let method_start = self.current_span();
        let method_name = self.expect_identifier()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        self.expect(Token::Colon)?;
        let return_type = self.parse_type()?;

        let throws = if self.match_token(&Token::Not) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        self.expect(Token::Semicolon)?;

        Ok(InterfaceMethod {
            name: method_name,
            params,
            return_type,
            throws,
            span: method_start,
        })
    }
}
