//! `class Name { … }` declarations and their constructor/field members.

use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_FUNCTION_IN_CLASS, ERR_FIELD_INITIALIZERS_NOT_SUPPORTED};
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{
    Annotation, ClassDecl, ClassMember, ConstructorDecl, DeclarationKind, StructField,
};

impl Parser {
    pub(crate) fn parse_class_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        let is_abstract = self.match_token(&Token::Abstract);
        self.expect(Token::Class)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        let base_class = if self.match_token(&Token::Extends) {
            Some(self.parse_type()?)
        } else {
            None
        };

        let interfaces = self.parse_implements_list_as_types()?;

        self.expect(Token::LBrace)?;
        let mut members = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each member
            self.skip_doc_comments();
            let _member_annotations = self.parse_annotations()?;

            if self.check(&Token::Constructor) {
                let ctor = self.parse_constructor()?;
                members.push(ClassMember::Constructor(ctor));
            } else {
                // Check for async before function
                let is_async = self.match_token(&Token::Async);

                // Use fn syntax if we see 'native' or 'fn', otherwise try type-first syntax
                let decl = if self.check(&Token::Native) || self.check(&Token::Fn) {
                    self.parse_fn_function_decl(is_async)?
                } else if self.is_function_declaration() {
                    self.parse_function_decl(is_async)?
                } else {
                    self.deny_async(is_async, "field")?;
                    let field = self.parse_class_field()?;
                    members.push(ClassMember::Field(field));
                    continue;
                };

                match decl {
                    DeclarationKind::Function(method) => {
                        members.push(ClassMember::Method(method));
                    }
                    _ => {
                        return Err(self.error(ERR_EXPECTED_FUNCTION_IN_CLASS));
                    }
                }
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Class(ClassDecl {
            name,
            is_abstract,
            base_class,
            interfaces,
            members,
            generic_params,
        }))
    }
    /// Parse a struct/class field: [visibility] [const] [volatile] name : type
    /// Shared by struct fields (with annotations) and class fields (without).
    pub(crate) fn parse_struct_field(
        &mut self,
        annotations: Vec<Annotation>,
    ) -> Result<StructField, ParseError> {
        let field_start = self.current_span();

        // Parse visibility and modifiers
        let (visibility, mutability, is_volatile) = self.parse_field_modifiers();

        // Official syntax: "name : type"
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let mut field_type = self.parse_type()?;

        field_type = self.parse_array_suffix(field_type)?;

        if self.check(&Token::Assign) {
            return Err(self.error(ERR_FIELD_INITIALIZERS_NOT_SUPPORTED));
        }

        self.parse_field_separator()?;

        Ok(StructField {
            name: field_name,
            field_type,
            annotations,
            visibility,
            is_shared: false,
            mutability,
            is_volatile,
            span: field_start,
        })
    }
    /// Parse a class field declaration: [visibility] [const] [volatile] name : type
    /// Wrapper around parse_struct_field with empty annotations.
    pub(crate) fn parse_class_field(&mut self) -> Result<StructField, ParseError> {
        self.parse_struct_field(vec![])
    }

    /// Parse constructor
    pub(crate) fn parse_constructor(&mut self) -> Result<ConstructorDecl, ParseError> {
        self.expect(Token::Constructor)?;
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        // Optional super() call
        let super_args = if self.match_token(&Token::Colon) {
            self.expect_identifier_value("super")?;
            self.expect(Token::LParen)?;
            let mut args = vec![];
            if !self.check(&Token::RParen) {
                loop {
                    args.push(self.parse_expression()?);
                    if !self.match_token(&Token::Comma) {
                        break;
                    }
                }
            }
            self.expect(Token::RParen)?;
            Some(args)
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(ConstructorDecl {
            params,
            body,
            super_args,
        })
    }
}
