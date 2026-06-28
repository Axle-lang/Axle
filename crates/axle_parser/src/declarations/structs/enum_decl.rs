//! `enum Name { variants }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, EnumDecl, EnumVariant};
use axle_lexer::Token;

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

        self.expect(Token::LBrace)?;
        let mut variants = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per variant: a malformed one is recorded and the body
            // resyncs to the next member, so one stray token never discards
            // the whole enum. See `parse_class_body`.
            match self.parse_enum_variant() {
                Ok(variant) => variants.push(variant),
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
        }))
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
