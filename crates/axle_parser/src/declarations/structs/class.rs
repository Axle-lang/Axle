//! `class Name { … }` declarations and their constructor/field members.

use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_FUNCTION_IN_CLASS, ERR_FIELD_INITIALIZERS_NOT_SUPPORTED};
use crate::parser::Parser;
use axle_ast::{
    Annotation, Block, ClassDecl, ClassMember, ConstructorDecl, DeclarationKind, StructField,
};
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
            // Recover per member: a malformed member is recorded and the
            // body resyncs to the next member start, so one stray token
            // never discards the whole class (which would unregister its
            // name and redden every reference to it). The error still lands
            // in the accumulator, so the non-recovering `parse` rejects the
            // file. Mirrors `parse_block`'s per-statement recovery.
            match self.parse_class_member() {
                Ok(member) => members.push(member),
                Err(e) => {
                    self.add_error(e);
                    self.synchronize_in_type_body();
                }
            }
        }

        self.expect(Token::RBrace)?;
        Ok(members)
    }

    /// Parse exactly one class/exception body member — constructor,
    /// destructor, method, or field. Leading doc comments and member
    /// annotations are consumed (annotations are not yet wired through
    /// `ClassMember`; struct fields keep theirs).
    fn parse_class_member(&mut self) -> Result<ClassMember, ParseError> {
        self.skip_doc_comments();
        let _member_annotations = self.parse_annotations()?;

        if self.check(&Token::Constructor) {
            return Ok(ClassMember::Constructor(self.parse_constructor()?));
        }

        if self.check(&Token::Drop) {
            return Ok(ClassMember::Destructor(self.parse_destructor()?));
        }

        match self.try_parse_method()? {
            Some(DeclarationKind::Function(method)) => Ok(ClassMember::Method(method)),
            Some(_) => Err(self.error(ERR_EXPECTED_FUNCTION_IN_CLASS)),
            None => Ok(ClassMember::Field(self.parse_class_field()?)),
        }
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

    /// Parse `drop() { body }` — the user destructor. It takes no
    /// parameters and declares no error set: the compiler still
    /// synthesises per-field cleanup, this body runs first. The
    /// reserved `drop` member is the symmetric counterpart of
    /// `constructor`; only the body travels on the AST
    /// (`ClassMember::Destructor`), keyed by sema on the class name.
    pub(crate) fn parse_destructor(&mut self) -> Result<Block, ParseError> {
        self.expect(Token::Drop)?;
        self.expect(Token::LParen)?;
        self.expect(Token::RParen)?;
        self.parse_block()
    }
}

#[cfg(test)]
mod destructor_tests {
    use crate::Parser;
    use axle_ast::{ClassMember, DeclarationKind};
    use axle_lexer::tokenize;

    fn parse_class(src: &str) -> Result<DeclarationKind, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map(|d| d.kind).map_err(|_| ())
    }

    #[test]
    fn test_parse_class_drop_member_lowers_to_destructor() {
        let kind = parse_class("class C { drop() { return; } }").expect("parse");
        let DeclarationKind::Class(c) = kind else {
            panic!("expected a class declaration");
        };
        assert!(
            c.members
                .iter()
                .any(|m| matches!(m, ClassMember::Destructor(_))),
            "`drop()` must parse to a ClassMember::Destructor"
        );
    }

    #[test]
    fn test_parse_class_drop_with_params_rejected() {
        // A destructor takes no parameters — `drop(x : i32)` must fail. The
        // class body recovers per member, so a malformed member surfaces
        // through the error accumulator rather than the return value: the
        // top-level `parse` rejects the file.
        let tokens = tokenize("class C { drop(x : i32) { return; } }").expect("lex");
        assert!(
            crate::parse(tokens).is_err(),
            "`drop(x : i32)` must be rejected as a parse error"
        );
    }

    #[test]
    fn test_parse_drop_is_reserved_outside_class() {
        // `drop` is a reserved keyword, so it can no longer name a free
        // function — `fn drop()` must fail to parse.
        let tokens = tokenize("fn drop() : i32 { return 0; }").expect("lex");
        let mut parser = Parser::new(tokens);
        assert!(parser.parse_declaration().is_err());
    }
}
