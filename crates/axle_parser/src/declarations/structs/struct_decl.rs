//! `struct Name { … }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{DeclarationKind, StructDecl};

impl Parser {
    /// Parse struct declaration: struct Name [implements Interface, ...] { field: type, ... }
    /// Also supports method declarations inside the struct body.
    pub(crate) fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        // Parse optional implements list
        let implements = self.parse_implements_list()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each member
            self.skip_doc_comments();
            let member_annotations = self.parse_annotations()?;

            // Check for method declaration: native, fn, or async keyword
            if self.check(&Token::Native) || self.check(&Token::Fn) {
                let is_async = false;
                let decl = self.parse_fn_function_decl(is_async)?;
                if let DeclarationKind::Function(method) = decl {
                    methods.push(method);
                }
            } else if self.check(&Token::Async) {
                let _ = self.match_token(&Token::Async);
                let decl = self.parse_fn_function_decl(true)?;
                if let DeclarationKind::Function(method) = decl {
                    methods.push(method);
                }
            } else if self.is_function_declaration() {
                let decl = self.parse_function_decl(false)?;
                if let DeclarationKind::Function(method) = decl {
                    methods.push(method);
                }
            } else {
                fields.push(self.parse_struct_field(member_annotations)?);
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
