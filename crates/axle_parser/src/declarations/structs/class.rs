//! `class Name { … }` declarations and their constructor/field members.

use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_FUNCTION_IN_CLASS, ERR_FIELD_INITIALIZERS_NOT_SUPPORTED};
use crate::parser::Parser;
use axle_ast::{Annotation, ClassDecl, ClassMember, ConstructorDecl, DeclarationKind, StructField};
use axle_lexer::Token;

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

        let members = self.parse_class_body()?;

        Ok(DeclarationKind::Class(ClassDecl {
            name,
            is_abstract,
            base_class,
            interfaces,
            members,
            generic_params,
            is_exception: false,
        }))
    }

    /// Parse a brace-delimited class body — fields, methods, and an
    /// explicit `constructor` — and return its members. Shared by
    /// `parse_class_decl` and `parse_exception_decl` so an `exception`
    /// body is parsed exactly like a `class` body.
    pub(crate) fn parse_class_body(&mut self) -> Result<Vec<ClassMember>, ParseError> {
        self.expect(Token::LBrace)?;
        let mut members = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            self.skip_doc_comments();
            // Annotations are parsed to consume them syntactically but
            // not yet wired through ClassMember (struct fields keep theirs).
            let _member_annotations = self.parse_annotations()?;

            if self.check(&Token::Constructor) {
                let ctor = self.parse_constructor()?;
                members.push(ClassMember::Constructor(ctor));
                continue;
            }

            match self.try_parse_method()? {
                Some(DeclarationKind::Function(method)) => {
                    members.push(ClassMember::Method(method));
                }
                Some(_) => return Err(self.error(ERR_EXPECTED_FUNCTION_IN_CLASS)),
                None => members.push(ClassMember::Field(self.parse_class_field()?)),
            }
        }

        self.expect(Token::RBrace)?;
        Ok(members)
    }

    /// Parse a struct/class field: [visibility] [const] [volatile] name : [own|shared] type
    /// Shared by struct fields (with annotations) and class fields (without).
    pub(crate) fn parse_struct_field(
        &mut self,
        annotations: Vec<Annotation>,
    ) -> Result<StructField, ParseError> {
        let field_start = self.current_span();
        let mods = self.parse_field_modifiers();

        // Official syntax: "name : type" (kept distinct from a future type-first form).
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;

        // Parse ownership qualifier: `own` or `shared` (optional).
        // `own` sets `is_shared = false` (exclusive ownership).
        // `shared` sets `is_shared = true` (shared ownership).
        let mut is_shared = false;
        if self.match_token(&Token::Own) {
            is_shared = false;
        } else if self.match_token(&Token::Shared) {
            is_shared = true;
        }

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
            visibility: mods.visibility,
            is_shared,
            mutability: mods.mutability,
            is_volatile: mods.is_volatile,
            is_readonly: mods.is_readonly,
            span: field_start,
        })
    }
    /// Parse a class field declaration: [visibility] [const] [volatile] name : type
    /// Wrapper around parse_struct_field with empty annotations.
    pub(crate) fn parse_class_field(&mut self) -> Result<StructField, ParseError> {
        self.parse_struct_field(vec![])
    }

    /// Parse `constructor(params) { body }`. A base constructor is
    /// invoked from inside the body with a `super(args);` statement (the
    /// first statement of a derived constructor), never as an initializer.
    pub(crate) fn parse_constructor(&mut self) -> Result<ConstructorDecl, ParseError> {
        self.expect(Token::Constructor)?;
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;
        // Optional `! E1, E2` error set — a constructor that may throw
        // declares it here, mirroring a function's return-type error set.
        let throws = if self.match_token(&Token::Not) {
            self.parse_exception_list()?
        } else {
            vec![]
        };
        let body = self.parse_block()?;
        Ok(ConstructorDecl {
            params,
            throws,
            body,
        })
    }
}
