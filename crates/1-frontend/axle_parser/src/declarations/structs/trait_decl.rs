//! `trait Name<...> : Super1, Super2 { fn sigs + default bodies + impl blocks }`.
//!
//! A trait method is introduced by `fn`. It is either signature-only —
//! closed by `;`, a required obligation — or carries a default body
//! `{ … }` offered to every implementer. An `impl Type : Trait { … }` block
//! equips a concrete type that cannot carry the `:` clause itself.

use axle_ast::{
    AxleType, DeclarationKind, TraitDecl, TraitImpl, TraitImplBody, TraitImplMethod, TraitMethod,
};

use axle_lexer::Token;

use crate::declarations::annotations::refuse_orphan_annotations;
use crate::error::ParseError;
use crate::messages::{self, OrphanAnnotationSite};
use crate::parser::Parser;

/// One parsed trait body item: a `fn` method, or an impl block.
enum TraitBodyItem {
    Method(TraitMethod),
    Impl(TraitImpl),
}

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
        let mut impls = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per body item, mirroring `parse_class_body`: a malformed
            // member is recorded and the body resyncs to the next member start.
            match self.parse_trait_body_item() {
                Ok(TraitBodyItem::Method(m)) => methods.push(m),
                Ok(TraitBodyItem::Impl(block)) => impls.push(block),
                Err(e) => {
                    let resync = e.resynchronises();
                    self.add_error(e);
                    if resync {
                        self.synchronize_in_type_body();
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
            impls,
            annotations: Vec::new(),
            span: decl_span,
        }))
    }

    /// Parse one trait body item — an impl block or a `fn` method. `impl` is
    /// a contextual keyword, recognised by spelling.
    fn parse_trait_body_item(&mut self) -> Result<TraitBodyItem, ParseError> {
        self.skip_doc_comments();
        let member_annotations = self.parse_annotations()?;
        refuse_orphan_annotations(&member_annotations, OrphanAnnotationSite::TraitMember)?;
        if matches!(self.peek(), Token::Identifier(s) if s == "impl") {
            Ok(TraitBodyItem::Impl(self.parse_impl_block()?))
        } else {
            Ok(TraitBodyItem::Method(self.parse_trait_method()?))
        }
    }

    /// Parse `impl Type : Trait { method => body, … }`.
    fn parse_impl_block(&mut self) -> Result<TraitImpl, ParseError> {
        let span = self.current_span();
        self.expect_identifier()?; // `impl`, contextual
        self.refuse_retired_impl_self()?;
        let target = self.parse_type()?;
        self.expect(Token::Colon)?;
        let trait_name = self.expect_identifier()?;
        self.expect(Token::LBrace)?;
        let mut methods = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            methods.push(self.parse_impl_block_method()?);
            self.match_token(&Token::Comma);
        }
        self.expect(Token::RBrace)?;
        Ok(TraitImpl {
            trait_name,
            target,
            methods,
            span,
        })
    }

    /// The old `impl Self { Type => body }` table. It has no replacement
    /// spelling, so the error names the new one instead of a generic parse
    /// failure.
    fn refuse_retired_impl_self(&mut self) -> Result<(), ParseError> {
        if matches!(self.peek(), Token::Identifier(s) if s == "Self") {
            return Err(self.error(messages::ERR_IMPL_SELF_RETIRED));
        }
        Ok(())
    }

    /// Parse one `method => body` arm.
    fn parse_impl_block_method(&mut self) -> Result<TraitImplMethod, ParseError> {
        let span = self.current_span();
        let name = self.expect_identifier()?;
        self.expect_arm_arrow()?;
        let body = self.parse_impl_block_body()?;
        Ok(TraitImplMethod { name, body, span })
    }

    fn parse_impl_block_body(&mut self) -> Result<TraitImplBody, ParseError> {
        if self.check(&Token::LBrace) {
            return Ok(TraitImplBody::Block(self.parse_block()?));
        }
        if matches!(self.peek(), Token::Identifier(s) if s == "unsupported") {
            self.advance();
            let Token::StringLiteral(msg) = self.peek().clone() else {
                return Err(self.error(messages::ERR_EXPECTED_MESSAGE_AFTER_UNSUPPORTED));
            };
            self.advance();
            return Ok(TraitImplBody::Unsupported(msg));
        }
        Ok(TraitImplBody::Expr(self.parse_expression()?))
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
    use axle_ast::{AxleType, DeclarationKind, TraitDecl, TraitImplBody};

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
    fn test_parse_trait_required_and_default_methods() {
        let t = parse_trait(
            "trait Serialize { fn toJson() : string; fn label() : string { return \"x\"; } }",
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
    fn test_parse_trait_impl_blocks() {
        let t = parse_trait(
            "trait Serialize { \
               fn toJson(self) : string; \
               fn size(self) : i32; \
               impl i32 : Serialize { \
                 toJson => intToString(self), \
                 size => 4, \
               } \
               impl bool : Serialize { \
                 toJson => { return select(self, \"t\", \"f\"); }, \
                 size => unsupported \"no size\", \
               } \
             }",
        );
        assert_eq!(t.methods.len(), 2);
        assert_eq!(t.impls.len(), 2);
        assert_eq!(t.impls[0].trait_name, "Serialize");
        assert!(matches!(t.impls[0].target, AxleType::I32));
        assert_eq!(t.impls[0].methods.len(), 2);
        assert!(matches!(t.impls[0].methods[0].body, TraitImplBody::Expr(_)));
        assert!(matches!(
            t.impls[1].methods[0].body,
            TraitImplBody::Block(_)
        ));
        assert!(matches!(
            t.impls[1].methods[1].body,
            TraitImplBody::Unsupported(ref m) if m == "no size"
        ));
    }

    #[test]
    fn test_parse_retired_impl_self_names_the_new_form() {
        let tokens = tokenize("trait T { fn m(self) : i32; impl Self { i32 => 1 } }").expect("lex");
        let errors = crate::parse(tokens).expect_err("the retired form must be rejected");
        assert!(
            errors
                .iter()
                .any(|e| e.to_string().contains("impl Type : Trait")),
            "{errors:?}"
        );
    }
}
