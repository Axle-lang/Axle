//! `class Name { … }` declarations and their constructor/field members.

use crate::declarations::structs::MemberProbe;
use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_FUNCTION_IN_CLASS, ERR_EXPECTED_METHOD_IN_WHEN};
use crate::parser::Parser;
use axle_ast::{
    Annotation, Block, ClassDecl, ClassMember, ConstructorDecl, DeclarationKind, StructField,
    WhenBlock,
};
use axle_lexer::Token;

/// One parsed class/exception body item: a regular member, or a
/// `when T: Bound { … }` conditional-method group. Routed into the
/// matching collection by `parse_class_body`'s recovering loop.
enum BodyItem {
    Member(ClassMember),
    When(WhenBlock),
}

impl Parser {
    pub(crate) fn parse_class_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        // `extern "C" class Name { … }` — the marker is consumed here rather
        // than at the dispatch so the two spellings share one parser and one
        // recovery path.
        let extern_abi = self.parse_extern_marker()?;
        self.expect(Token::Class)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        // `class Foo : Base, Trait` — a unified supertype list sema
        // classifies (the registered class id becomes the base, the rest
        // traits).
        let (base_class, traits) = self.parse_supertypes()?;

        let (members, when_blocks) = self.parse_class_body()?;

        Ok(DeclarationKind::Class(ClassDecl {
            name,
            base_class,
            traits,
            members,
            generic_params,
            when_blocks,
            is_exception: false,
            extern_abi,
            annotations: Vec::new(),
        }))
    }

    /// Parse a `when T: A + B { fn … }` conditional-method group. `when`
    /// is contextual: a field literally named `when` (`when : T`) is not
    /// a block — the caller only enters here when an identifier follows.
    fn parse_when_block(&mut self) -> Result<WhenBlock, ParseError> {
        let span = self.current_span();
        let _when = self.expect_identifier()?; // "when"
        let type_param = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let bounds = self.parse_bound_list()?;
        self.expect(Token::LBrace)?;
        let mut methods = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            self.skip_doc_comments();
            let member_annotations = self.parse_annotations()?;
            match self.try_parse_member()? {
                MemberProbe::Method(boxed) => match *boxed {
                    DeclarationKind::Function(mut m) => {
                        m.annotations = member_annotations;
                        methods.push(m);
                    }
                    _ => return Err(self.error(ERR_EXPECTED_METHOD_IN_WHEN)),
                },
                MemberProbe::Field { .. } => return Err(self.error(ERR_EXPECTED_METHOD_IN_WHEN)),
            }
        }
        self.expect(Token::RBrace)?;
        Ok(WhenBlock {
            type_param,
            bounds,
            methods,
            span,
        })
    }

    /// Parse a brace-delimited class body — fields, methods, and an
    /// explicit `constructor` — and return its members. Shared by
    /// `parse_class_decl` and `parse_exception_decl` so an `exception`
    /// body is parsed exactly like a `class` body.
    pub(crate) fn parse_class_body(
        &mut self,
    ) -> Result<(Vec<ClassMember>, Vec<WhenBlock>), ParseError> {
        self.expect(Token::LBrace)?;
        let mut members = vec![];
        let mut when_blocks = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per body item: a malformed member / `when` block is
            // recorded and the body resyncs to the next member start, so one
            // stray token never discards the whole class (which would
            // unregister its name and redden every reference to it). The
            // error still lands in the accumulator, so the non-recovering
            // `parse` rejects the file. Mirrors `parse_block`'s per-statement
            // recovery.
            match self.parse_class_body_item() {
                Ok(BodyItem::Member(member)) => members.push(member),
                Ok(BodyItem::When(block)) => when_blocks.push(block),
                Err(e) => {
                    self.add_error(e);
                    self.synchronize_in_type_body();
                }
            }
        }

        self.expect(Token::RBrace)?;
        Ok((members, when_blocks))
    }

    /// Parse exactly one class/exception body item — a `when T: Bound { … }`
    /// conditional-method group, or a member (constructor, destructor,
    /// method, or field). Leading doc comments are consumed; a method's
    /// annotations travel onto its [`axle_ast::FunctionDecl`], which is the
    /// only place a member can carry them.
    fn parse_class_body_item(&mut self) -> Result<BodyItem, ParseError> {
        self.skip_doc_comments();
        let member_annotations = self.parse_annotations()?;

        // `when T: Bound { … }` — contextual. Only a `when` followed by an
        // identifier (the gated type param) is a block; `when` followed by
        // `:` is an ordinary field named `when`.
        if matches!(self.peek(), Token::Identifier(s) if s == "when")
            && matches!(self.peek_ahead(1), Token::Identifier(_))
        {
            return Ok(BodyItem::When(self.parse_when_block()?));
        }

        if self.check(&Token::Constructor) {
            return Ok(BodyItem::Member(ClassMember::Constructor(
                self.parse_constructor()?,
            )));
        }

        if self.check(&Token::Drop) {
            return Ok(BodyItem::Member(ClassMember::Destructor(
                self.parse_destructor()?,
            )));
        }

        match self.try_parse_member()? {
            MemberProbe::Method(boxed) => match *boxed {
                DeclarationKind::Function(mut method) => {
                    method.annotations = member_annotations;
                    Ok(BodyItem::Member(ClassMember::Method(method)))
                }
                _ => Err(self.error(ERR_EXPECTED_FUNCTION_IN_CLASS)),
            },
            // A field's annotations are carried, not dropped: sema
            // refuses the ones it does not read, and it can only refuse
            // what reaches it. `static` is carried for the same reason —
            // a class is the one member list that has a home for it.
            MemberProbe::Field { is_static } => Ok(BodyItem::Member(ClassMember::Field(
                self.parse_struct_field(member_annotations, is_static)?,
            ))),
        }
    }

    /// Parse a struct/class field: [visibility] [const] [volatile] name : [own|shared] type
    /// Shared by struct and class fields; both carry their annotations.
    pub(crate) fn parse_struct_field(
        &mut self,
        annotations: Vec<Annotation>,
        is_static: bool,
    ) -> Result<StructField, ParseError> {
        let field_start = self.current_span();
        let mods = self.parse_field_modifiers()?;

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

        // `name : T = expr` — a default a struct literal uses when it does not
        // supply the field. Parsed for every field shape; whether the
        // *declaration* may carry one is a struct-vs-class question, and sema
        // is where that is known.
        let default = if self.match_token(&Token::Assign) {
            Some(Box::new(self.parse_expression()?))
        } else {
            None
        };

        self.parse_field_separator()?;

        Ok(StructField {
            is_static,
            name: field_name,
            field_type,
            annotations,
            visibility: mods.visibility,
            is_shared,
            mutability: mods.mutability,
            is_volatile: mods.is_volatile,
            is_readonly: mods.is_readonly,
            default,
            span: field_start,
        })
    }
    /// Parse a class field declaration: [visibility] [const] [volatile] name : type
    /// Wrapper around parse_struct_field with empty annotations.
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

    #[test]
    fn test_parse_class_when_block() {
        let kind = parse_class(
            "class Vec<T> { \
               fn push(x : T) { return; } \
               when T: Ord + Hashable { \
                 fn sort() { return; } \
                 fn max(self) : T { return self.get(0); } \
               } \
             }",
        )
        .expect("parse");
        let DeclarationKind::Class(c) = kind else {
            panic!("expected a class declaration");
        };
        assert_eq!(c.when_blocks.len(), 1);
        assert_eq!(c.when_blocks[0].type_param, "T");
        assert_eq!(
            c.when_blocks[0].bounds,
            vec!["Ord".to_string(), "Hashable".to_string()]
        );
        assert_eq!(c.when_blocks[0].methods.len(), 2);
        // The gated methods are NOT flattened into the plain member list.
        assert_eq!(c.members.len(), 1);
    }

    #[test]
    fn test_field_named_when_is_not_a_block() {
        // `when : i32` is an ordinary field, not a `when` block —
        // disambiguated by the token after `when` (`:` vs an identifier).
        let kind = parse_class("class C { when : i32 }").expect("parse");
        let DeclarationKind::Class(c) = kind else {
            panic!("expected a class declaration");
        };
        assert!(c.when_blocks.is_empty());
        assert_eq!(c.members.len(), 1);
    }
}
