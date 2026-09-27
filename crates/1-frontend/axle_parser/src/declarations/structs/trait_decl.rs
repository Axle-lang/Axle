//! `trait Name<...> : Super1, Super2 { fn sigs + default bodies }`.
//!
//! A trait method is introduced by `fn`. It is either signature-only —
//! closed by `;`, a required obligation — or carries a default body
//! `{ … }` offered to every implementer. Supertraits are listed after `:`.

use axle_ast::{AxleType, DeclarationKind, ImplSelfBody, ImplSelfBranch, TraitDecl, TraitMethod};

use axle_lexer::Token;

use crate::declarations::annotations::refuse_orphan_annotations;
use crate::error::ParseError;
use crate::messages::{self, OrphanAnnotationSite};
use crate::parser::Parser;

/// One parsed trait body item: a `fn` method obligation/default, or an
/// `impl Self { … }` table (which expands to several primitive branches).
/// Lets `parse_trait_decl`'s body loop recover per item.
enum TraitBodyItem {
    Method(TraitMethod),
    ImplSelf(Vec<ImplSelfBranch>),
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
        let mut impl_self = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per body item, mirroring `parse_class_body`: a malformed
            // member is recorded and the body resyncs to the next member start,
            // so one stray token never discards the whole trait (which would
            // unregister its name and redden every reference to it). The error
            // still lands in the accumulator, so the non-recovering `parse`
            // rejects the file.
            match self.parse_trait_body_item() {
                Ok(TraitBodyItem::Method(m)) => methods.push(m),
                Ok(TraitBodyItem::ImplSelf(branches)) => impl_self.extend(branches),
                Err(e) => {
                    self.add_error(e);
                    self.synchronize_in_type_body();
                }
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Trait(TraitDecl {
            name,
            generic_params,
            supertraits,
            methods,
            impl_self,
            annotations: Vec::new(),
            span: decl_span,
        }))
    }

    /// Parse one trait body item — an `impl Self { … }` table or a `fn`
    /// method. `impl` is a contextual keyword (not reserved), recognised by
    /// spelling. Leading doc comments are consumed; `TraitMethod` and
    /// `ImplSelfBranch` carry no annotation list, so a non-empty one here is
    /// refused rather than silently dropped.
    fn parse_trait_body_item(&mut self) -> Result<TraitBodyItem, ParseError> {
        self.skip_doc_comments();
        let member_annotations = self.parse_annotations()?;
        refuse_orphan_annotations(&member_annotations, OrphanAnnotationSite::TraitMember)?;
        if matches!(self.peek(), Token::Identifier(s) if s == "impl") {
            Ok(TraitBodyItem::ImplSelf(self.parse_impl_self_table()?))
        } else {
            Ok(TraitBodyItem::Method(self.parse_trait_method()?))
        }
    }

    /// Parse the central `impl Self { Type => body, … }` table.
    fn parse_impl_self_table(&mut self) -> Result<Vec<ImplSelfBranch>, ParseError> {
        // `impl` and `Self` are contextual identifiers here.
        let kw = self.expect_identifier()?;
        debug_assert_eq!(kw, "impl");
        let self_kw = self.expect_identifier()?;
        if self_kw != "Self" {
            return Err(self.error(messages::ERR_EXPECTED_SELF_AFTER_IMPL));
        }
        self.expect(Token::LBrace)?;
        let mut branches = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            branches.push(self.parse_impl_self_branch()?);
            // Branches are comma-separated; a trailing comma before `}`
            // is allowed, and the last branch may omit it.
            self.match_token(&Token::Comma);
        }
        self.expect(Token::RBrace)?;
        Ok(branches)
    }

    /// Parse one `Type => body` branch of an `impl Self` table.
    fn parse_impl_self_branch(&mut self) -> Result<ImplSelfBranch, ParseError> {
        let span = self.current_span();
        let pattern = self.parse_type_pattern()?;
        self.expect_arm_arrow()?;
        let body = self.parse_impl_self_body()?;
        Ok(ImplSelfBranch {
            pattern,
            body,
            span,
        })
    }

    /// Parse the right side of an `impl Self` branch. Disambiguation:
    /// `{ … }` is a block; `unsupported "msg"` is the failure branch; a
    /// bare identifier immediately followed by `,` / `}` is a delegation
    /// (form B); anything else is an inline expression (form A).
    fn parse_impl_self_body(&mut self) -> Result<ImplSelfBody, ParseError> {
        if self.check(&Token::LBrace) {
            return Ok(ImplSelfBody::Block(self.parse_block()?));
        }
        if matches!(self.peek(), Token::Identifier(s) if s == "unsupported") {
            self.advance();
            if let Token::StringLiteral(msg) = self.peek().clone() {
                self.advance();
                return Ok(ImplSelfBody::Unsupported(msg));
            }
            return Err(self.error(messages::ERR_EXPECTED_MESSAGE_AFTER_UNSUPPORTED));
        }
        if let Token::Identifier(name) = self.peek().clone() {
            if matches!(self.peek_ahead(1), Token::Comma | Token::RBrace) {
                self.advance();
                return Ok(ImplSelfBody::Delegate(name));
            }
        }
        Ok(ImplSelfBody::Expr(self.parse_expression()?))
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
    use axle_ast::{DeclarationKind, TraitDecl};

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
    fn test_parse_trait_impl_self_table() {
        use axle_ast::ImplSelfBody;
        let t = parse_trait(
            "trait Serialize { \
               fn toJson() : string; \
               impl Self { \
                 i32 => intToString, \
                 bool => select(self, \"t\", \"f\"), \
                 f64 => { return floatToString(self); }, \
                 _ => unsupported \"not serializable\", \
               } \
             }",
        );
        assert_eq!(t.methods.len(), 1);
        assert_eq!(t.impl_self.len(), 4);
        assert!(matches!(t.impl_self[0].body, ImplSelfBody::Delegate(ref n) if n == "intToString"));
        assert!(matches!(t.impl_self[1].body, ImplSelfBody::Expr(_)));
        assert!(matches!(t.impl_self[2].body, ImplSelfBody::Block(_)));
        assert!(matches!(t.impl_self[3].body, ImplSelfBody::Unsupported(_)));
    }
}
