//! `struct Name { … }` declarations.

use axle_ast::declaration::{DeclarationKind, FunctionDecl, StructDecl, StructField};

use axle_lexer::Token;

use crate::declarations::structs::MemberProbe;
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// One parsed struct-body member — a field or a method — routed into the
/// matching collection by `parse_struct_decl`.
enum StructBodyMember {
    Field(StructField),
    Method(FunctionDecl),
}

impl Parser {
    /// Parse struct declaration: `struct Name [: Trait, ...] { field: type, ... }`.
    /// Every supertype of a struct is a trait. Also supports method
    /// declarations inside the struct body.
    pub(crate) fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        // `extern "C" struct Name { … }` — the marker is consumed here rather
        // than at the dispatch so the two spellings share one parser and one
        // recovery path.
        let extern_abi = self.parse_extern_marker()?;
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;
        let traits = self.parse_supertype_names()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let start = self.pos;
            // Recover per member: a malformed field/method is recorded and
            // the body resyncs to the next member, so one stray token never
            // discards the whole struct. See `parse_class_body`.
            match self.parse_struct_member() {
                Ok(Some(StructBodyMember::Field(field))) => fields.push(field),
                Ok(Some(StructBodyMember::Method(method))) => methods.push(method),
                Ok(None) => {}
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

        Ok(DeclarationKind::Struct(StructDecl {
            name,
            fields,
            methods,
            generic_params,
            traits,
            extern_abi,
            annotations: Vec::new(),
        }))
    }

    /// Parse one struct-body member — a method (`fn` shape) or a field.
    /// Returns `None` for a method shape that isn't a function (mirrors the
    /// inline form's silent skip; should not occur in practice).
    fn parse_struct_member(&mut self) -> Result<Option<StructBodyMember>, ParseError> {
        self.skip_doc_comments();
        let start = self.current_span();
        let member_annotations = self.parse_annotations()?;

        match self.try_parse_member(start)? {
            // A method carries its own annotations, as it does in a class
            // body: they are what `@target` and the rest are read from,
            // and a method that lost them applies everywhere.
            MemberProbe::Method(boxed) => match *boxed {
                DeclarationKind::Function(mut method) => {
                    method.annotations = member_annotations;
                    Ok(Some(StructBodyMember::Method(method)))
                }
                _ => Ok(None),
            },
            // A `static` field is class-level storage, and a struct is a value
            // with no class behind it to hold one. Refused rather than parsed
            // into an ordinary field, which is what a dropped modifier means.
            MemberProbe::Field {
                is_static: true, ..
            } => Err(self.error(messages::ERR_STATIC_ON_STRUCT_FIELD)),
            MemberProbe::Field {
                is_static: false,
                visibility,
            } => Ok(Some(StructBodyMember::Field(self.parse_struct_field(
                member_annotations,
                false,
                visibility,
            )?))),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::DeclarationKind;

    use axle_lexer::tokenize;

    fn parse_struct(src: &str) -> DeclarationKind {
        let tokens = tokenize(src).expect("lex");
        let program = crate::parse(tokens).expect("parse");
        program
            .declarations
            .into_iter()
            .next()
            .expect("one declaration")
            .kind
    }

    /// A field owns what its type says, so a qualifier in front of the type is
    /// refused rather than parsed and ignored.
    #[test]
    fn test_parse_field_ownership_qualifier_is_refused() {
        for qualifier in ["own", "shared"] {
            let src = format!("class C {{ inner : {qualifier} Leaf; }}");
            let tokens = tokenize(&src).expect("lex");
            let (program, errors) = crate::parse_recovering(tokens);
            assert_eq!(
                errors.len(),
                1,
                "{qualifier}: one mistake is one error: {errors:?}"
            );
            assert_eq!(
                errors[0].message,
                crate::messages::ERR_FIELD_OWNERSHIP_QUALIFIER
            );
            let field_kept = program.declarations.iter().any(|d| {
                matches!(&d.kind, axle_ast::declaration::DeclarationKind::Class(c)
                    if c.members.iter().any(|m| matches!(m, axle_ast::declaration::ClassMember::Field(f) if f.name == "inner")))
            });
            assert!(field_kept, "{qualifier}: the field survives its qualifier");
        }
    }

    /// A field typed `Shared<T>` states its ownership in the type, the only form.
    #[test]
    fn test_parse_field_shared_type_is_accepted() {
        parse_struct("class C { inner : Shared<Leaf>; }");
    }

    /// A struct method's annotations are parsed and must land on it: an
    /// annotation nobody can read is a condition that decides nothing.
    #[test]
    fn test_parse_struct_method_keeps_its_annotations() {
        let DeclarationKind::Struct(s) = parse_struct(
            "struct S {\n    @target(os = linux)\n    fn go(self) : i32 { return 1; }\n}",
        ) else {
            panic!("expected a struct declaration");
        };
        let method = s.methods.first().expect("the method parses");
        assert_eq!(
            method.annotations.len(),
            1,
            "the annotation above a struct method belongs to it"
        );
        assert_eq!(method.annotations[0].name, "target");
    }

    /// And a field's still reach the field, which is the path that
    /// already worked.
    #[test]
    fn test_parse_struct_field_keeps_its_annotations() {
        let DeclarationKind::Struct(s) =
            parse_struct("struct S {\n    @target(os = linux)\n    x : i32,\n}")
        else {
            panic!("expected a struct declaration");
        };
        let field = s.fields.first().expect("the field parses");
        assert_eq!(field.annotations.len(), 1);
    }
}
