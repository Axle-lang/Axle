//! `enum Name { variants }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, EnumDecl, EnumVariant};
use axle_lexer::Token;

impl Parser {
    pub(crate) fn parse_enum_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Enum)?;
        let name = self.expect_identifier()?;

        self.expect(Token::LBrace)?;
        let mut variants = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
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

            self.match_token(&Token::Comma);

            variants.push(EnumVariant {
                name: variant_name,
                fields,
                span: variant_start,
            });
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Enum(EnumDecl { name, variants }))
    }
}
