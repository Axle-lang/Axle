//! `class Name { … }` declarations and their constructor/field members.

use axle_ast::declaration::{
    Annotation, ClassDecl, ClassMember, ConstructorDecl, DeclarationKind, DestructorDecl,
    FunctionDecl, ReceiverKind, StructField, Visibility, WhenBlock,
};
use axle_ast::Span;

use axle_lexer::Token;

use crate::declarations::annotations::refuse_orphan_annotations;
use crate::declarations::structs::MemberProbe;
use crate::error::ParseError;
use crate::messages::{
    self, OrphanAnnotationSite, ERR_EXPECTED_FUNCTION_IN_CLASS, ERR_EXPECTED_METHOD_IN_WHEN,
    ERR_FIELD_OWNERSHIP_QUALIFIER,
};
use crate::parser::Parser;

/// A member spelled with this word is not a constructor: the refusal names the class's own name instead.
const RETIRED_CONSTRUCTOR_WORD: &str = "constructor";

/// One parsed class/exception body item: a regular member, or a
/// `when T is Bound { … }` conditional-method group. Routed into the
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

        // `class Foo extends Base : TraitA, TraitB`. A class named in the `:`
        // list is not a base: sema, which alone knows a class from a trait,
        // refuses it and points at `extends`.
        let base_class = self.parse_extends()?;
        let traits = self.parse_declared_traits()?;

        let (members, when_blocks) = self.parse_class_body(&name)?;

        Ok(DeclarationKind::Class(ClassDecl {
            name,
            base_class,
            traits,
            members,
            generic_params,
            when_blocks,
            extern_abi,
            annotations: Vec::new(),
        }))
    }

    /// Parse a `when T is A + B { fn … }` conditional-method group. `when`
    /// is contextual: a field literally named `when` (`when : T`) is not
    /// a block — the caller only enters here when an identifier follows.
    fn parse_when_block(&mut self) -> Result<WhenBlock, ParseError> {
        let span = self.current_span();
        let _when = self.expect_identifier()?; // "when"
        let type_param = self.expect_identifier()?;
        self.expect(Token::Is)?;
        let bounds = self.parse_bound_list()?;
        self.expect(Token::LBrace)?;
        let mut methods = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            self.skip_doc_comments();
            let start = self.current_span();
            let member_annotations = self.parse_annotations()?;
            let head = self.current_span();
            match self.try_parse_member(start)? {
                MemberProbe::Method(boxed) => match *boxed {
                    DeclarationKind::Function(mut m) => {
                        self.refuse_receiverless_method(&m, head)?;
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
            bounds: bounds.names,
            bound_args: bounds.arguments,
            methods,
            span,
        })
    }

    /// Parse a brace-delimited class body — fields, methods, and the
    /// constructors, each named `class_name` — and return its members. Shared by
    /// `parse_class_decl` and `parse_exception_decl` so an `exception`
    /// body is parsed exactly like a `class` body.
    pub(crate) fn parse_class_body(
        &mut self,
        class_name: &str,
    ) -> Result<(Vec<ClassMember>, Vec<WhenBlock>), ParseError> {
        self.expect(Token::LBrace)?;
        let mut members = vec![];
        let mut when_blocks = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let start = self.pos;
            // Recover per body item: a malformed member / `when` block is recorded
            // and the body resyncs to the next member start, so one stray token never
            // discards the whole class (unregistering its name and reddening every
            // reference). The error still lands in the accumulator, so `parse` rejects.
            match self.parse_class_body_item(class_name) {
                Ok(BodyItem::Member(member)) => members.push(member),
                Ok(BodyItem::When(block)) => when_blocks.push(block),
                Err(e) => {
                    let resync = e.resynchronises();
                    self.add_error(e);
                    if resync {
                        self.skip_type_member_from(start);
                    }
                }
            }
        }

        self.expect(Token::RBrace)?;
        Ok((members, when_blocks))
    }

    /// Parse exactly one class/exception body item — a `when T is Bound { … }`
    /// conditional-method group, or a member (constructor, destructor,
    /// method, or field). Leading doc comments are consumed; a method's or a
    /// field's annotations travel onto its own node, and one before any other
    /// item is refused rather than silently dropped.
    fn parse_class_body_item(&mut self, class_name: &str) -> Result<BodyItem, ParseError> {
        self.skip_doc_comments();
        let start = self.current_span();
        let member_annotations = self.parse_annotations()?;

        // `when T is Bound { … }` — contextual. Only a `when` followed by an
        // identifier (the gated type param) is a block; `when` followed by
        // `:` is an ordinary field named `when`.
        if matches!(self.peek(), Token::Identifier(s) if s == "when")
            && matches!(self.peek_ahead(1), Token::Identifier(_))
        {
            refuse_orphan_annotations(&member_annotations, OrphanAnnotationSite::WhenHeader)?;
            return Ok(BodyItem::When(self.parse_when_block()?));
        }

        if self.at_named_constructor(class_name) {
            refuse_orphan_annotations(&member_annotations, OrphanAnnotationSite::Constructor)?;
            return Ok(BodyItem::Member(ClassMember::Constructor(
                self.parse_constructor(start)?,
            )));
        }

        if self.check(&Token::Drop) {
            refuse_orphan_annotations(&member_annotations, OrphanAnnotationSite::Destructor)?;
            return Ok(BodyItem::Member(ClassMember::Destructor(
                self.parse_destructor(start)?,
            )));
        }

        self.refuse_marked_constructor(class_name)?;
        self.refuse_member_call_without_fn(class_name)?;

        let head = self.current_span();
        match self.try_parse_member(start)? {
            MemberProbe::Method(boxed) => match *boxed {
                DeclarationKind::Function(mut method) => {
                    self.refuse_receiverless_method(&method, head)?;
                    method.annotations = member_annotations;
                    Ok(BodyItem::Member(ClassMember::Method(method)))
                }
                _ => Err(self.error(ERR_EXPECTED_FUNCTION_IN_CLASS)),
            },
            // A field's annotations are carried, not dropped: sema
            // refuses the ones it does not read, and it can only refuse
            // what reaches it. `static` is carried for the same reason —
            // a class is the one member list that has a home for it.
            MemberProbe::Field {
                is_static,
                visibility,
            } => Ok(BodyItem::Member(ClassMember::Field(
                self.parse_struct_field(member_annotations, is_static, visibility)?,
            ))),
        }
    }

    /// Whether the body item starts with the class's own name followed by `(`:
    /// the constructor, which is named after its class.
    fn at_named_constructor(&self, class_name: &str) -> bool {
        matches!(self.peek(), Token::Identifier(name) if name == class_name)
            && matches!(self.peek_ahead(1), Token::LParen)
    }

    /// A constructor takes no `pub`, `pub(…)` or `static`: `new` reaches it
    /// wherever the class itself is visible.
    fn refuse_marked_constructor(&self, class_name: &str) -> Result<(), ParseError> {
        let after_marker = match (self.peek(), self.peek_ahead(1)) {
            (Token::Pub, Token::LParen) => 4,
            (Token::Pub | Token::Static, _) => 1,
            _ => return Ok(()),
        };
        let names_class =
            matches!(self.peek_ahead(after_marker), Token::Identifier(n) if n == class_name);
        match names_class && matches!(self.peek_ahead(after_marker + 1), Token::LParen) {
            true => Err(ParseError::with_hint(
                messages::marked_constructor(class_name, &self.peek()),
                self.current_span(),
                messages::hint_marked_constructor(class_name),
            )),
            false => Ok(()),
        }
    }

    /// A name followed by `(` that is not the class's name and has no `fn`
    /// before it. With a `self` it is a method that lost its `fn`; without one it
    /// may also be a constructor given the wrong name.
    fn refuse_member_call_without_fn(&self, class_name: &str) -> Result<(), ParseError> {
        let (Token::Identifier(name), Token::LParen) = (self.peek(), self.peek_ahead(1)) else {
            return Ok(());
        };
        let (message, hint) = if name == RETIRED_CONSTRUCTOR_WORD {
            (
                messages::constructor_keyword_retired(class_name),
                messages::hint_constructor_keyword_retired(class_name),
            )
        } else if self.first_parameter_is_self() {
            (
                messages::method_without_fn(&name),
                messages::hint_method_without_fn(&name),
            )
        } else {
            (
                messages::member_call_without_fn(&name, class_name),
                messages::hint_member_call_without_fn(&name, class_name),
            )
        };
        Err(ParseError::with_hint(message, self.current_span(), hint))
    }

    /// Whether the member at the cursor, `name(…)`, takes `self`, `mut self` or
    /// `own self` first.
    fn first_parameter_is_self(&self) -> bool {
        match self.peek_ahead(2) {
            Token::SelfKw => true,
            Token::Mut | Token::Own => matches!(self.peek_ahead(3), Token::SelfKw),
            _ => false,
        }
    }

    /// A class method acts on an object, so it names `self`; one that needs no
    /// object is a `static fn`. A struct or enum keeps its receiver-less
    /// associated functions: only the class body asks this.
    ///
    /// `head` is the member's first token after its annotations: the refusal
    /// underlines that token rather than the whole body.
    fn refuse_receiverless_method(
        &self,
        method: &FunctionDecl,
        head: Span,
    ) -> Result<(), ParseError> {
        match (method.receiver_kind(), method.is_static) {
            (ReceiverKind::None, false) => Err(ParseError::with_hint(
                messages::class_method_without_receiver(&method.name),
                head,
                messages::hint_class_method_without_receiver(&method.name),
            )),
            (ReceiverKind::None, true)
            | (ReceiverKind::Borrowed | ReceiverKind::Mut | ReceiverKind::Own, _) => Ok(()),
        }
    }

    /// `own` or `shared` in front of a field's type, which a field has no use for.
    /// `shared` is an ordinary name, so it counts only when a type follows.
    fn at_field_ownership_qualifier(&self) -> bool {
        match self.peek() {
            Token::Own => true,
            Token::Identifier(word) => {
                word == "shared"
                    && (matches!(self.peek_ahead(1), Token::Identifier(_))
                        || Self::is_type_token(&self.peek_ahead(1)))
            }
            _ => false,
        }
    }

    /// Parse a struct/class field: [visibility] [const] name : type
    /// Shared by struct and class fields; both carry their annotations.
    pub(crate) fn parse_struct_field(
        &mut self,
        annotations: Vec<Annotation>,
        is_static: bool,
        visibility: Visibility,
    ) -> Result<StructField, ParseError> {
        let field_start = self.current_span();
        let mods = self.parse_field_modifiers(visibility)?;

        // "name : type" is the only field form: the name is read first, then the colon.
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;

        // A field owns what its type says (`T`, `Shared<T>`, `Weak<T>`); a
        // qualifier in front of the type would say nothing the type does not.
        if self.at_field_ownership_qualifier() {
            let refusal = self.error(ERR_FIELD_OWNERSHIP_QUALIFIER);
            self.add_error(refusal);
            self.advance();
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
            mutability: mods.mutability,
            is_readonly: mods.is_readonly,
            default,
            span: field_start,
        })
    }
    /// Parse a class field declaration: [visibility] [const] name : type
    /// Wrapper around parse_struct_field with empty annotations.
    /// Parse `Name(params) { body }`, `Name` being the class's own name. A base
    /// constructor is invoked from inside the body with a `super(args);`
    /// statement (the first statement of a derived constructor), never as an
    /// initializer.
    pub(crate) fn parse_constructor(&mut self, start: Span) -> Result<ConstructorDecl, ParseError> {
        self.expect_identifier()?;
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
            span: start.merge(self.previous_span()),
            params,
            throws,
            body,
        })
    }

    /// Parse `drop() { body }` — the user destructor. It takes no
    /// parameters and declares no error set: the compiler still
    /// synthesises per-field cleanup, this body runs first. The
    /// reserved `drop` member is the symmetric counterpart of
    /// `constructor`; its body and span travel on the AST
    /// (`ClassMember::Destructor`), keyed by sema on the class name.
    pub(crate) fn parse_destructor(&mut self, start: Span) -> Result<DestructorDecl, ParseError> {
        self.expect(Token::Drop)?;
        self.expect(Token::LParen)?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;
        Ok(DestructorDecl {
            span: start.merge(self.previous_span()),
            body,
        })
    }
}

#[cfg(test)]
mod destructor_tests {
    use axle_ast::declaration::{ClassMember, DeclarationKind};

    use axle_lexer::tokenize;

    use crate::Parser;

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
        // `drop` is a reserved keyword, so it cannot name a free function:
        // `fn drop()` must fail to parse.
        let tokens = tokenize("fn drop() : i32 { return 0; }").expect("lex");
        let mut parser = Parser::new(tokens);
        assert!(parser.parse_declaration().is_err());
    }

    #[test]
    fn test_parse_annotation_before_constructor_is_rejected() {
        let tokens = tokenize("class C { @fastt C() { return; } }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }

    #[test]
    fn test_parse_annotation_before_destructor_is_rejected() {
        let tokens = tokenize("class C { C() {} @fastt drop() { return; } }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }

    /// Only the methods inside a `when` block carry annotations, not its header.
    #[test]
    fn test_parse_annotation_before_when_header_is_rejected() {
        let tokens = tokenize(
            "class C<T> { C() {} @fastt when T is Ord { fn m(self) : i32 { return 1; } } }",
        )
        .expect("lex");
        assert!(crate::parse(tokens).is_err());
    }

    #[test]
    fn test_parse_class_when_block() {
        let kind = parse_class(
            "class Vec<T> { \
               fn push(self, x : T) { return; } \
               when T is Ord + Hashable { \
                 fn sort(self) { return; } \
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

    fn first_error(src: &str) -> crate::error::ParseError {
        let tokens = tokenize(src).expect("lex");
        crate::parse(tokens)
            .expect_err("the source must not parse")
            .remove(0)
    }

    #[test]
    fn test_parse_class_method_without_receiver_is_refused_with_both_spellings() {
        let error = first_error("class C { fn zero() : i32 { return 0; } }");
        assert!(error.message.contains("`zero`"), "{error:?}");
        let hint = error.hint.expect("the refusal carries a hint");
        assert!(hint.contains("fn zero(self"), "{hint}");
        assert!(hint.contains("static fn zero("), "{hint}");
    }

    #[test]
    fn test_parse_class_static_and_instance_methods_are_accepted() {
        let src =
            "class C { static fn zero() : i32 { return 0; } fn one(self) : i32 { return 1; } }";
        assert!(crate::parse(tokenize(src).expect("lex")).is_ok());
    }

    #[test]
    fn test_parse_class_when_block_method_without_receiver_is_refused() {
        let error = first_error("class C<T> { when T is Ord { fn zero() : i32 { return 0; } } }");
        assert!(error.message.contains("`zero`"), "{error:?}");
    }

    #[test]
    fn test_parse_struct_and_enum_keep_receiverless_associated_functions() {
        let src = "struct S { x : i32; fn make() : S { return S { x : 1 }; } } \
                   enum E { A, B, fn first() : E { return E::A; } }";
        assert!(crate::parse(tokenize(src).expect("lex")).is_ok());
    }

    /// The condition is read with `is`: a `:` there would declare a bound, which
    /// a `when` group only tests.
    #[test]
    fn test_parse_class_when_block_with_a_colon_is_refused() {
        let tokens =
            tokenize("class Vec<T> { when T : Ord { fn sort() { return; } } }").expect("lex");
        let errors = crate::parse(tokens).expect_err("`when T : Ord` must not parse");
        assert!(
            errors.iter().any(|e| e.to_string().contains("`is`")),
            "the refusal names the token to write: {errors:?}"
        );
    }

    /// A `when` bound keeps its type arguments beside its name, as a generic
    /// parameter's bound does.
    #[test]
    fn test_parse_class_when_bound_keeps_its_type_arguments() {
        let kind = parse_class(
            "class Vec<T> { when T is Iterable<i32> + Ord { fn sort(self) { return; } } }",
        )
        .expect("parse");
        let DeclarationKind::Class(c) = kind else {
            panic!("expected a class declaration");
        };
        let block = &c.when_blocks[0];
        assert_eq!(
            block.bounds,
            vec!["Iterable".to_string(), "Ord".to_string()]
        );
        assert_eq!(
            block.bound_args,
            vec![vec![axle_ast::types::AxleType::I32], vec![]]
        );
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

#[cfg(test)]
mod visibility_tests {
    use axle_ast::declaration::{ClassDecl, ClassMember, DeclarationKind, Visibility};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse_class(src: &str) -> Result<ClassDecl, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        match parser.parse_declaration().map_err(|_| ())?.kind {
            DeclarationKind::Class(c) => Ok(c),
            _ => Err(()),
        }
    }

    /// `(visibility, is_static)` of the class's single method.
    fn only_method(src: &str) -> (Visibility, bool) {
        let c = parse_class(src).expect("parse");
        let m = c
            .members
            .iter()
            .find_map(|m| match m {
                ClassMember::Method(f) => Some(f),
                _ => None,
            })
            .expect("a method");
        (m.visibility, m.is_static)
    }

    /// The rung an absent marker stands for is resolved in sema, not here:
    /// writing `pub(file)` into the AST would put it into `axle fmt`'s
    /// output on every unmarked method.
    #[test]
    fn test_parse_class_method_without_marker_is_private() {
        assert_eq!(
            only_method("class C { fn m(self) : i32 { return 1; } }"),
            (Visibility::Private, false)
        );
    }

    #[test]
    fn test_parse_class_method_carries_each_rung() {
        for (marker, rung) in [
            ("pub", Visibility::Public),
            ("pub(crate)", Visibility::Crate),
            ("pub(file)", Visibility::File),
            ("pub(derived)", Visibility::Derived),
        ] {
            let src = format!("class C {{ {marker} fn m(self) : i32 {{ return 1; }} }}");
            assert_eq!(only_method(&src), (rung, false), "{marker}");
        }
    }

    /// A method's modifiers read in the same order a field's do, which is
    /// the whole point of the ordering: one grammar, not two.
    #[test]
    fn test_parse_class_method_reads_visibility_then_static() {
        assert_eq!(
            only_method("class C { pub static fn m() : i32 { return 1; } }"),
            (Visibility::Public, true)
        );
    }

    /// The reverse order is not a second spelling of the same thing. Asserted
    /// through the whole-program entry point, which is where a member's parse
    /// error surfaces — `parse_declaration` alone recovers past it.
    #[test]
    fn test_parse_class_static_before_visibility_is_rejected() {
        let tokens = tokenize("class C { static pub fn m() : i32 { return 1; } }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }

    /// A native method takes a rung like any other: the marker sits in front
    /// of the whole `[static] [extern "abi"] fn` run.
    #[test]
    fn test_parse_class_extern_method_carries_its_rung() {
        assert_eq!(
            only_method("class C { pub extern \"C\" fn m(self) : i32; }"),
            (Visibility::Public, false)
        );
    }

    /// A field and a method put the same two words in the same order.
    #[test]
    fn test_parse_class_field_reads_visibility_then_static() {
        let c = parse_class("class C { pub(file) static MAX : i32 = 1; }").expect("parse");
        let f = c
            .members
            .iter()
            .find_map(|m| match m {
                ClassMember::Field(f) => Some(f),
                _ => None,
            })
            .expect("a field");
        assert_eq!(f.visibility, Visibility::File);
        assert!(f.is_static);
    }
}

#[cfg(test)]
mod constructor_tests {
    use axle_ast::declaration::{ClassMember, DeclarationKind};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn constructor_count(src: &str) -> usize {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        let kind = parser.parse_declaration().expect("parse").kind;
        let members = match kind {
            DeclarationKind::Class(class) => class.members,
            DeclarationKind::Exception(exception) => exception.members,
            other => panic!("expected a class or an exception, got {other:?}"),
        };
        members
            .iter()
            .filter(|m| matches!(m, ClassMember::Constructor(_)))
            .count()
    }

    fn refusal(src: &str) -> String {
        let errors = crate::parse(tokenize(src).expect("lex")).expect_err("must be refused");
        errors[0].message.clone()
    }

    /// The constructor carries the name of its class.
    #[test]
    fn test_parse_class_constructor_named_after_its_class() {
        assert_eq!(
            constructor_count("class Point { Point(x : i32) { return; } }"),
            1
        );
    }

    /// Overloads are several members with the same name, told apart by their parameters.
    #[test]
    fn test_parse_class_constructor_overloads_are_each_a_member() {
        let src = "class Point { Point() { return; } Point(x : i32) { return; } }";
        assert_eq!(constructor_count(src), 2);
    }

    /// A generic class names its constructor without the parameter list.
    #[test]
    fn test_parse_class_constructor_of_a_generic_class() {
        assert_eq!(
            constructor_count("class Box<T> { Box(v : T) { return; } }"),
            1
        );
    }

    /// An exception body is a class body: its constructor is named after it too.
    #[test]
    fn test_parse_exception_constructor_named_after_its_exception() {
        let src = "exception Bad extends Exception { Bad(message : string) { super(message); } }";
        assert_eq!(constructor_count(src), 1);
    }

    /// The error set follows the parameters, as a function's does.
    #[test]
    fn test_parse_class_constructor_keeps_its_error_set() {
        let src = "class File { File(path : string) ! IoError { return; } }";
        assert_eq!(constructor_count(src), 1);
    }

    /// A member written `constructor(…)` is refused with the class's own name.
    #[test]
    fn test_parse_class_constructor_word_names_its_replacement() {
        let message = refusal("class Point { constructor(x : i32) { return; } }");
        assert!(message.contains("written `Point(…)`"), "{message}");
    }

    /// A name that is not the class's, with no `fn` before it, is refused with
    /// both spellings the writer may have meant.
    #[test]
    fn test_parse_class_member_call_without_fn_is_refused_with_both_spellings() {
        let message = refusal("class Point { Pointt(x : i32) { return; } }");
        assert!(message.contains("`Pointt`"), "{message}");
        assert!(message.contains("constructor of `Point`"), "{message}");
    }

    /// A visibility in front of a constructor is refused by name.
    #[test]
    fn test_parse_class_constructor_with_pub_says_it_takes_none() {
        for marker in ["pub", "pub(file)", "static"] {
            let message = refusal(&format!("class P {{ {marker} P(x : i32) {{ return; }} }}"));
            assert!(
                message.starts_with("the constructor of `P` takes no"),
                "{message}"
            );
        }
    }

    /// A method that lost its `fn` is told apart from a constructor by its name.
    #[test]
    fn test_parse_class_method_without_fn_is_refused() {
        for receiver in ["self", "mut self", "own self"] {
            let message = refusal(&format!("class Point {{ run({receiver}) {{ return; }} }}"));
            assert_eq!(message, "method `run` is missing its `fn`");
        }
    }

    fn errors_of(src: &str) -> usize {
        crate::parse_recovering(tokenize(src).expect("lex")).1.len()
    }

    /// One malformed member earns one error, whatever its parameters and its body
    /// hold, and the members after it are still read.
    #[test]
    fn test_parse_class_malformed_member_earns_one_error() {
        for member in [
            "constructor(x : i32, y : i32) { self.x = x; self.y = y; }",
            "run(self, n : i32) : i32 { let a = n; return a; }",
            "fn run(self, n i32, m : i32) : i32 { return n; }",
            "fn run(self) -> i32 { return 1; }",
            "x i32;",
        ] {
            let src = format!("class P {{ {member} fn last(self) {{ return; }} }}");
            assert_eq!(errors_of(&src), 1, "{member}");
        }
    }

    /// A malformed field that lacks its `;` does not take the next one with it.
    #[test]
    fn test_parse_class_malformed_field_without_semicolon_keeps_the_next_member() {
        let tokens = tokenize("class P { x i32 y : i32; }").expect("lex");
        let (program, errors) = crate::parse_recovering(tokens);
        assert_eq!(errors.len(), 1);
        assert!(format!("{program:?}").contains("\"y\""), "{program:?}");
    }

    /// A field named like its class stays a field: only a `(` makes a constructor.
    #[test]
    fn test_parse_class_field_named_like_its_class_is_a_field() {
        assert_eq!(constructor_count("class Point { Point : i32; }"), 0);
    }

    /// A struct has no constructors: its body keeps the method grammar.
    #[test]
    fn test_parse_struct_does_not_read_a_named_constructor() {
        let tokens = tokenize("struct Point { Point(x : i32) { return; } }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }
}
