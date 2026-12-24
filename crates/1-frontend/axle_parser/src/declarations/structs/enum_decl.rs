//! `enum Name { variants }` declarations.

use axle_ast::declaration::{
    Annotation, DeclarationKind, EnumDecl, EnumVariant, FunctionDecl, RawConversion,
};
use axle_ast::types::AxleType;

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
        let decl_span = self.current_span();
        self.expect(Token::Enum)?;
        let name = self.expect_identifier()?;

        // `enum E as i32 : Area, Serialize` — the representation after `as`,
        // the traits after `:`.
        let backing = self.parse_enum_backing()?;
        let traits = self.parse_enum_traits()?;

        self.expect(Token::LBrace)?;
        let mut variants = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let start = self.pos;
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
                        self.skip_type_member_from(start);
                    }
                }
            }
        }

        self.expect(Token::RBrace)?;

        let mut decl = EnumDecl {
            name,
            backing,
            variants,
            methods,
            traits,
            raw_conversion: RawConversion::NotOffered,
        };
        self.offer_raw_conversion(&mut decl, decl_span)?;
        Ok(DeclarationKind::Enum(decl))
    }

    /// `as <backing>`, the tag's representation, or nothing. `as` says how the
    /// enum is represented, as `x as i32` says how a value is converted. A
    /// non-integer backing (`enum E as f32`) is still parsed so sema reports it
    /// as one.
    fn parse_enum_backing(&mut self) -> Result<Option<AxleType>, ParseError> {
        match self.match_token(&Token::As) {
            true => Ok(Some(self.parse_type()?)),
            false => Ok(None),
        }
    }

    /// `: <traits…>`, the traits the enum declares, or an empty list. A
    /// primitive written after `:` is the representation in the place it used
    /// to take, refused by name with the `as` spelling.
    fn parse_enum_traits(&mut self) -> Result<Vec<String>, ParseError> {
        let mut traits = vec![];
        if !self.match_token(&Token::Colon) {
            return Ok(traits);
        }
        loop {
            if Self::is_type_token(&self.peek()) {
                return Err(self.error_hint(
                    messages::ERR_ENUM_BACKING_AFTER_COLON,
                    messages::HINT_ENUM_BACKING_AFTER_COLON,
                ));
            }
            traits.push(self.expect_identifier()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        Ok(traits)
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
