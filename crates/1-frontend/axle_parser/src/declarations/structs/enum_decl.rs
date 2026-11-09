//! `enum Name { variants }` declarations.

use axle_ast::{Annotation, AxleType, DeclarationKind, EnumDecl, EnumVariant, FunctionDecl};

use axle_lexer::Token;

use crate::declarations::annotations::refuse_orphan_annotations;
use crate::declarations::structs::MemberProbe;
use crate::error::ParseError;
use crate::messages::{self, OrphanAnnotationSite};
use crate::parser::Parser;

/// One parsed enum-body member — a variant or a method — routed into the
/// matching collection by `parse_enum_decl`. Mirrors the struct body's
/// field/method split.
enum EnumBodyMember {
    Variant(EnumVariant),
    Method(FunctionDecl),
}

impl Parser {
    pub(crate) fn parse_enum_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Enum)?;
        let name = self.expect_identifier()?;

        // Optional `: <backing?>, <traits…>` supertype clause. A leading
        // primitive type is the backing tag width (`enum E : i32`); every
        // other name — and anything after a comma — is a trait
        // (`enum E : Area`, `enum Flags : i32, Serialize`).
        let (backing, implements) = self.parse_enum_supertypes()?;

        self.expect(Token::LBrace)?;
        let mut variants = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per member: a malformed variant/method is recorded and
            // the body resyncs to the next member, so one stray token never
            // discards the whole enum. See `parse_class_body`.
            match self.parse_enum_member() {
                Ok(EnumBodyMember::Variant(variant)) => variants.push(variant),
                Ok(EnumBodyMember::Method(method)) => methods.push(method),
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

        Ok(DeclarationKind::Enum(EnumDecl {
            name,
            backing,
            variants,
            methods,
            implements,
        }))
    }

    /// Parse the enum `: <backing?>, <traits…>` supertype clause. Returns
    /// the optional backing type (tag width) and the trait names.
    ///
    /// Classification rule: the first supertype is the backing type when it
    /// is a primitive type token — these can never name a trait, since a
    /// trait reference is an identifier — and a trait otherwise. Every
    /// entry after the first comma is a trait. A leading non-integer
    /// primitive (`enum E : f32`) is still routed to the backing so sema
    /// reports it as a non-integer backing rather than a missing trait.
    fn parse_enum_supertypes(&mut self) -> Result<(Option<AxleType>, Vec<String>), ParseError> {
        if !self.match_token(&Token::Colon) {
            return Ok((None, vec![]));
        }
        let mut backing = None;
        let mut implements = vec![];
        if Self::is_type_token(&self.peek()) {
            backing = Some(self.parse_type()?);
        } else {
            implements.push(self.expect_identifier()?);
        }
        while self.match_token(&Token::Comma) {
            implements.push(self.expect_identifier()?);
        }
        Ok((backing, implements))
    }

    /// Parse one enum-body member — a method (`fn` shape) or a variant.
    /// The `fn` keyword unambiguously starts a method; everything else is a
    /// variant, so a variant name never collides with the method form.
    ///
    /// A method carries its own annotations, as it does in a class or struct
    /// body; a variant has nothing an annotation could apply to, so one written
    /// before it is refused rather than dropped.
    fn parse_enum_member(&mut self) -> Result<EnumBodyMember, ParseError> {
        self.skip_doc_comments();
        let start = self.current_span();
        let member_annotations = self.parse_annotations()?;
        match self.try_parse_member(start)? {
            // A `fn`-shaped member that isn't a function is a parser
            // inconsistency; fall through to the variant path rather than
            // silently dropping it (mirrors the struct member split).
            MemberProbe::Method(boxed) => match *boxed {
                DeclarationKind::Function(mut method) => {
                    method.annotations = member_annotations;
                    Ok(EnumBodyMember::Method(method))
                }
                _ => self.parse_annotated_variant(&member_annotations),
            },
            // A `static` before an enum variant has nothing to modify — a
            // variant is not storage. Refused, so the spelling cannot parse
            // and mean nothing.
            MemberProbe::Field {
                is_static: true, ..
            } => Err(self.error(messages::ERR_STATIC_ON_ENUM_VARIANT)),
            MemberProbe::Field {
                is_static: false, ..
            } => self.parse_annotated_variant(&member_annotations),
        }
    }

    fn parse_annotated_variant(
        &mut self,
        annotations: &[Annotation],
    ) -> Result<EnumBodyMember, ParseError> {
        refuse_orphan_annotations(annotations, OrphanAnnotationSite::EnumVariant)?;
        Ok(EnumBodyMember::Variant(self.parse_enum_variant()?))
    }

    /// Parse one enum variant: `Name [(T, …)] [= discriminant] [,]`.
    fn parse_enum_variant(&mut self) -> Result<EnumVariant, ParseError> {
        let variant_start = self.current_span();
        let variant_name = self.expect_identifier()?;

        let fields = if self.check(&Token::LParen) {
            self.advance();
            let mut field_types = vec![];
            if !self.check(&Token::RParen) {
                loop {
                    field_types.push(self.parse_type()?);
                    if !self.match_token(&Token::Comma) {
                        break;
                    }
                }
            }
            self.expect(Token::RParen)?;
            field_types
        } else {
            vec![]
        };

        // Optional explicit discriminant: `Red = 5`.
        let discriminant = if self.match_token(&Token::Assign) {
            Some(self.parse_expression()?)
        } else {
            None
        };

        self.match_token(&Token::Comma);

        Ok(EnumVariant {
            name: variant_name,
            fields,
            discriminant,
            span: variant_start,
        })
    }
}
