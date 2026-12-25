//! `impl Trait for Type { fn method(self) : Ret { body } … }` at module level.
//!
//! `impl` and `for`'s place after a type are contextual: `impl` is a word only
//! at the start of a declaration, so a variable named `impl` stays legal. A
//! method is written as any method is, and `{ unsupported "msg" }` is the body
//! of one the type answers without being callable.

use axle_ast::declaration::{DeclarationKind, TraitImpl, TraitImplBody, TraitImplMethod};
use axle_ast::types::AxleType;

use axle_lexer::Token;

use crate::declarations::annotations::refuse_orphan_annotations;
use crate::error::ParseError;
use crate::messages::{self, OrphanAnnotationSite};
use crate::parser::Parser;

/// The contextual word that opens an impl block.
pub(crate) const IMPL: &str = "impl";
/// The body marker of a method the type answers without being callable.
const UNSUPPORTED: &str = "unsupported";

impl Parser {
    /// Whether the cursor stands on the `impl` that opens a block.
    pub(crate) fn at_impl_block(&self) -> bool {
        matches!(self.peek(), Token::Identifier(word) if word == IMPL)
    }

    /// Parse `impl Trait for Target { methods }`.
    pub(crate) fn parse_impl_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        let span = self.current_span();
        self.advance(); // `impl`
        let trait_ref = self.parse_trait_path()?;
        if !self.match_token(&Token::For) {
            return Err(self.error_hint(messages::ERR_IMPL_EXPECTED_FOR, messages::HINT_IMPL_FORM));
        }
        let target = self.parse_type()?;
        self.expect(Token::LBrace)?;
        let mut methods = Vec::new();
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let start = self.pos;
            match self.parse_impl_method() {
                Ok(method) => methods.push(method),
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
        Ok(DeclarationKind::Impl(TraitImpl {
            trait_ref,
            target,
            methods,
            span,
        }))
    }

    /// The trait an `impl` names: a name, qualified by its modules
    /// (`geo::Shape`), with its type arguments (`Source<i32>`).
    fn parse_trait_path(&mut self) -> Result<AxleType, ParseError> {
        let mut name = self.expect_identifier()?;
        while self.match_token(&Token::ColonColon) {
            name.push_str("::");
            name.push_str(&self.expect_identifier()?);
        }
        let generic_args = self.maybe_parse_type_args()?;
        Ok(AxleType::Named { name, generic_args })
    }

    /// Parse one method: `fn name(params) [: Ret] [! E…] { body }`.
    fn parse_impl_method(&mut self) -> Result<TraitImplMethod, ParseError> {
        self.skip_doc_comments();
        let annotations = self.parse_annotations()?;
        refuse_orphan_annotations(&annotations, OrphanAnnotationSite::TraitMember)?;
        let span = self.current_span();
        self.expect(Token::Fn)?;
        let name = self.expect_identifier()?;
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;
        let return_type = match self.match_token(&Token::Colon) {
            true => self.parse_type()?,
            false => AxleType::Void,
        };
        let throws = match self.match_token(&Token::Not) {
            true => self.parse_exception_list()?,
            false => Vec::new(),
        };
        let body = self.parse_impl_method_body()?;
        Ok(TraitImplMethod {
            name,
            params,
            return_type,
            throws,
            body,
            span,
        })
    }

    /// `{ unsupported "msg" }` or an ordinary block. A method with no body
    /// (`;`) is refused: the block is the type's implementation, and a
    /// signature alone is the trait's.
    fn parse_impl_method_body(&mut self) -> Result<TraitImplBody, ParseError> {
        if !self.check(&Token::LBrace) {
            return Err(self.error_hint(
                messages::ERR_IMPL_METHOD_WITHOUT_BODY,
                messages::HINT_IMPL_METHOD_WITHOUT_BODY,
            ));
        }
        let marks_unsupported =
            matches!(self.peek_ahead(1), Token::Identifier(word) if word == UNSUPPORTED);
        if !marks_unsupported {
            return Ok(TraitImplBody::Block(self.parse_block()?));
        }
        self.advance(); // `{`
        self.advance(); // `unsupported`
        let Token::StringLiteral(message) = self.peek().clone() else {
            return Err(self.error(messages::ERR_EXPECTED_MESSAGE_AFTER_UNSUPPORTED));
        };
        self.advance();
        self.match_token(&Token::Semicolon);
        self.expect(Token::RBrace)?;
        Ok(TraitImplBody::Unsupported(message))
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::{DeclarationKind, TraitImpl, TraitImplBody};
    use axle_ast::types::AxleType;

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse_impl(src: &str) -> TraitImpl {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        match parser.parse_declaration().expect("parse").kind {
            DeclarationKind::Impl(block) => block,
            other => panic!("expected an impl block, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_impl_decl_reads_trait_target_and_methods() {
        let block = parse_impl(
            "impl Serialize for i32 { \
               fn toJson(self) : string { return intToString(self); } \
               fn size(self) : i32 { unsupported \"no size\" } \
             }",
        );
        assert_eq!(block.trait_name(), Some("Serialize"));
        assert!(matches!(block.target, AxleType::I32));
        assert_eq!(block.methods.len(), 2);
        assert_eq!(block.methods[0].params.len(), 1);
        assert!(matches!(block.methods[0].body, TraitImplBody::Block(_)));
        assert!(matches!(
            block.methods[1].body,
            TraitImplBody::Unsupported(ref m) if m == "no size"
        ));
    }

    #[test]
    fn test_parse_impl_decl_reads_a_qualified_trait() {
        let block = parse_impl("impl geo::Shape for f64 { fn area(self) : f64 { return self; } }");
        assert_eq!(block.trait_name(), Some("Shape"));
    }

    #[test]
    fn test_parse_impl_decl_without_for_is_refused() {
        let tokens = tokenize("impl i32 : Serialize { }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }

    #[test]
    fn test_parse_impl_method_without_body_is_refused() {
        let tokens = tokenize("impl Serialize for i32 { fn size(self) : i32; }").expect("lex");
        assert!(crate::parse(tokens).is_err());
    }
}
