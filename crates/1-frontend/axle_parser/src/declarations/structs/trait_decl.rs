//! `trait Name<...> : Super1, Super2 { fn sigs + default bodies }`.
//!
//! A trait method is introduced by `fn`. It is either signature-only —
//! closed by `;`, a required obligation — or carries a default body
//! `{ … }` offered to every declarer. A type declared elsewhere is given
//! the trait by a module-level `impl Trait for Type` block (`trait_impl`), so
//! an `impl` written inside the body is refused and pointed there.

use axle_ast::declaration::{DeclarationKind, TraitDecl, TraitMethod, SELF_RECEIVER_NAME};
use axle_ast::types::AxleType;

use axle_lexer::Token;

use crate::declarations::annotations::refuse_orphan_annotations;
use crate::error::ParseError;
use crate::messages::{self, OrphanAnnotationSite};
use crate::parser::Parser;

impl Parser {
    /// Parse a trait declaration.
    pub(crate) fn parse_trait_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        let decl_span = self.current_span();
        self.expect(Token::Trait)?;
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;

        // Optional supertraits after `:` — `trait Display : Show, Debug`.
        // Mirrors `class Foo : Bar` (the `:` lists capabilities); a
        // conforming type must also satisfy each supertrait.
        let supertraits = if self.match_token(&Token::Colon) {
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
            let start = self.pos;
            // Recover per body item, mirroring `parse_class_body`: a malformed
            // member is recorded and the body resyncs to the next member start.
            match self.parse_trait_body_item() {
                Ok(m) => methods.push(m),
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

        Ok(DeclarationKind::Trait(TraitDecl {
            name,
            generic_params,
            supertraits,
            methods,
            annotations: Vec::new(),
            span: decl_span,
        }))
    }

    /// Parse one trait body item, a `fn` method. An `impl` block written
    /// here is refused by name: it belongs at module level.
    fn parse_trait_body_item(&mut self) -> Result<TraitMethod, ParseError> {
        self.skip_doc_comments();
        let member_annotations = self.parse_annotations()?;
        refuse_orphan_annotations(&member_annotations, OrphanAnnotationSite::TraitMember)?;
        if self.at_impl_block() {
            return Err(self.error_hint(messages::ERR_IMPL_INSIDE_TRAIT, messages::HINT_IMPL_FORM));
        }
        self.parse_trait_method()
    }

    /// Parse one trait method: `fn name(params) : Ret [! E…] (; | { body })`.
    fn parse_trait_method(&mut self) -> Result<TraitMethod, ParseError> {
        let span = self.current_span();
        // `fn` is the required method-signature marker — a trait method reads
        // the same as any other function declaration, with no bare form.
        self.expect(Token::Fn)?;
        let name = self.expect_identifier()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;
        if params.first().is_none_or(|p| p.name != SELF_RECEIVER_NAME) {
            return Err(ParseError::with_hint(
                messages::trait_method_without_receiver(&name),
                span,
                messages::hint_trait_method_without_receiver(&name),
            ));
        }

        // Return type is optional (`fn close()` ≡ `: void`).
        let return_type = if self.match_token(&Token::Colon) {
            self.parse_type()?
        } else {
            AxleType::Void
        };

        let throws = if self.match_token(&Token::Not) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        // A default body `{ … }`, or a signature-only obligation `;`.
        let default_body = if self.check(&Token::LBrace) {
            Some(self.parse_block()?)
        } else {
            self.expect(Token::Semicolon)?;
            None
        };

        Ok(TraitMethod {
            name,
            params,
            return_type,
            throws,
            default_body,
            span,
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::{DeclarationKind, TraitDecl};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse_trait(src: &str) -> TraitDecl {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        match parser.parse_declaration().expect("parse").kind {
            DeclarationKind::Trait(t) => t,
            other => panic!("expected trait, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_trait_method_without_receiver_is_refused_with_the_spelling() {
        let tokens = tokenize("trait T { fn tick() : i32; }").expect("lex");
        let error = crate::parse(tokens)
            .expect_err("a trait method without `self` must not parse")
            .remove(0);
        assert!(error.message.contains("`tick`"), "{error:?}");
        let hint = error.hint.expect("the refusal carries a hint");
        assert!(hint.contains("fn tick(self"), "{hint}");
    }

    #[test]
    fn test_parse_trait_required_and_default_methods() {
        let t = parse_trait(
            "trait Serialize { fn toJson(self) : string; fn label(self) : string { return \"x\"; } }",
        );
        assert_eq!(t.name, "Serialize");
        assert_eq!(t.methods.len(), 2);
        assert!(
            t.methods[0].default_body.is_none(),
            "toJson is signature-only"
        );
        assert!(
            t.methods[1].default_body.is_some(),
            "label has a default body"
        );
        assert!(t.supertraits.is_empty());
    }

    #[test]
    fn test_parse_trait_with_supertraits_and_generics() {
        let t = parse_trait("trait Display<T> : Show, Debug { fn show() : string; }");
        assert_eq!(t.generic_params.len(), 1);
        assert_eq!(t.supertraits.len(), 2);
    }

    #[test]
    fn test_parse_annotation_before_trait_method_is_rejected() {
        let tokens = tokenize("trait T { @fastt fn m() : i32; }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }

    #[test]
    fn test_parse_impl_inside_a_trait_names_the_module_level_form() {
        let tokens =
            tokenize("trait T { fn m(self) : i32; impl i32 : T { m => 1, } }").expect("lex");
        let errors = crate::parse(tokens).expect_err("an impl inside a trait is refused");
        assert!(
            errors
                .iter()
                .any(|e| format!("{e:?}").contains("impl Trait for Type")),
            "{errors:?}"
        );
    }
}
