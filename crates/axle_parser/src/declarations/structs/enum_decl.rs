//! `enum Name { variants }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, EnumDecl, EnumVariant, FunctionDecl};
use axle_lexer::Token;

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

        // Optional backing type: `enum E : i32 { … }` (tag width).
        let backing = if self.match_token(&Token::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };

        // Optional trait list: `enum E implements Speaks { … }`. The `:`
        // form is reserved for the backing type, so trait conformance is
        // spelled with the `implements` keyword (matching struct/class).
        let implements = self.parse_implements_list()?;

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
                    self.add_error(e);
                    self.synchronize_in_type_body();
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

    /// Parse one enum-body member — a method (`fn` shape) or a variant.
    /// The `fn` keyword unambiguously starts a method; everything else is a
    /// variant, so a variant name never collides with the method form.
    fn parse_enum_member(&mut self) -> Result<EnumBodyMember, ParseError> {
        match self.try_parse_method()? {
            Some(DeclarationKind::Function(method)) => Ok(EnumBodyMember::Method(method)),
            // A `fn`-shaped member that isn't a function is a parser
            // inconsistency; fall through to the variant path rather than
            // silently dropping it (mirrors the struct member split).
            Some(_) | None => Ok(EnumBodyMember::Variant(self.parse_enum_variant()?)),
        }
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
