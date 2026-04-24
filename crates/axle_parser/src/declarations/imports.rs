//! Export declaration parsing. `import` was retired in favour of
//! Rust-style `use` in
//! `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md` Phase 6 — the
//! keyword is kept reserved so bare occurrences in source surface a
//! targeted rewrite message via [`parse_import_retired`].

use crate::error::ParseError;
use crate::messages::ERR_IMPORT_RETIRED;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{DeclarationKind, ExportItem};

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

    /// Report the retired `import` keyword as a parser error. The
    /// body is never lowered — we only skip past the declaration to
    /// keep recovery useful.
    pub(crate) fn parse_import_retired(&mut self) -> Result<DeclarationKind, ParseError> {
        let err = self.error(ERR_IMPORT_RETIRED);
        // Best-effort skip: consume until we find a `;` so the rest
        // of the file still produces useful diagnostics.
        while !self.is_at_end() && !self.match_token(&Token::Semicolon) {
            self.advance();
        }
        Err(err)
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
