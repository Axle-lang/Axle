//! Import and export declaration parsing.

use crate::error::ParseError;
use crate::messages::ERR_EXPECTED_MODULE_SOURCE;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{DeclarationKind, ExportItem, ImportDecl, ImportItem};

impl Parser {
    /// Parse a comma-separated list of `{ name [as alias], ... }` items.
    /// Returns tuples of (name, optional_alias, span) — caller maps to specific item types.
    pub(crate) fn parse_named_alias_list(
        &mut self,
    ) -> Result<Vec<(String, Option<String>, axle_ast::Span)>, ParseError> {
        self.expect(Token::LBrace)?;
        let mut items = vec![];
        loop {
            let item_start = self.current_span();
            let name = self.expect_identifier()?;
            let alias = if self.match_token(&Token::As) {
                Some(self.expect_identifier()?)
            } else {
                None
            };
            let span = item_start.merge(self.previous_span());
            items.push((name, alias, span));

            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        self.expect(Token::RBrace)?;
        Ok(items)
    }

    /// Parse import declaration
    pub(crate) fn parse_import(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Import)?;

        let items = self
            .parse_named_alias_list()?
            .into_iter()
            .map(|(name, alias, span)| ImportItem { name, alias, span })
            .collect();

        self.expect(Token::From)?;
        let source = if let Token::StringLiteral(s) = self.peek() {
            let s = s.clone();
            self.advance();
            s
        } else {
            return Err(self.error(ERR_EXPECTED_MODULE_SOURCE));
        };

        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::Import(ImportDecl { items, source }))
    }

    /// Parse export list: export { X, Y as Z };
    pub(crate) fn parse_export_list(&mut self) -> Result<DeclarationKind, ParseError> {
        let items = self
            .parse_named_alias_list()?
            .into_iter()
            .map(|(name, alias, span)| ExportItem { name, alias, span })
            .collect();

        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::ExportList(items))
    }
}
