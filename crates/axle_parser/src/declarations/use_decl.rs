//! Rust-style `use` declaration parsing.
//!
//! See `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md` §4 for the
//! target grammar. This module handles Phase 2 of that roadmap —
//! parser only; sema still consumes the legacy `ImportDecl` until a
//! follow-up rolls over the lowering.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::declaration::{PathSegment, UseDecl, UseItem, UseTree};
use axle_ast::{DeclarationKind, Token};

impl Parser {
    /// Parse a `use ...;` directive.
    ///
    /// Grammar (audit §4):
    ///
    /// ```text
    /// use_decl      ::= "use" use_path ";"
    /// use_path      ::= ident ("::" use_tail)*
    /// use_tail      ::= ident | "{" use_items "}"
    /// use_items     ::= use_item ("," use_item)* ","?
    /// use_item      ::= ident ("as" ident)?
    ///                 | ident "::" use_tail
    /// ```
    ///
    /// Only the common forms are currently exercised; empty groups
    /// (`use a::{};`) and trailing `::` both surface as parse errors
    /// with the constants defined in [`crate::messages`].
    pub(crate) fn parse_use(&mut self) -> Result<DeclarationKind, ParseError> {
        let start = self.current_span();
        self.expect(Token::Use)?;

        // First segment is always a bare identifier — enforced so
        // we don't accept `use ::foo;` or `use "std/io"::foo;`.
        let mut path = vec![self.parse_path_segment()?];
        let tree;
        loop {
            if !self.match_token(&Token::ColonColon) {
                // No more `::` — whichever identifier we just parsed
                // is the leaf. Allow a trailing `as alias`.
                let last = path.pop().expect("path starts with one segment");
                let alias = if self.match_token(&Token::As) {
                    Some(self.expect_identifier()?)
                } else {
                    None
                };
                let span = last.span.merge(self.previous_span());
                tree = UseTree::Leaf {
                    name: last.name,
                    alias,
                    span,
                };
                break;
            }

            // After `::`, either another identifier (continue the
            // path) or a `{` group (terminal). Nothing else is valid.
            if self.check(&Token::LBrace) {
                let items = self.parse_use_group()?;
                tree = UseTree::Group(items);
                break;
            }

            match self.peek() {
                Token::Identifier(_) => path.push(self.parse_path_segment()?),
                _ => {
                    return Err(self.error(&format!(
                        "Expected identifier or `{{` after `::` in use path, got {:?}",
                        self.peek()
                    )));
                }
            }
        }

        self.expect(Token::Semicolon)?;
        let span = start.merge(self.previous_span());
        Ok(DeclarationKind::Use(UseDecl { path, tree, span }))
    }

    fn parse_path_segment(&mut self) -> Result<PathSegment, ParseError> {
        let span_start = self.current_span();
        let name = self.expect_identifier()?;
        Ok(PathSegment {
            name,
            span: span_start.merge(self.previous_span()),
        })
    }

    /// Parse the contents of a braced group: `{ X, Y as Z, a::b }`.
    /// Returns at least one item — an empty group is a parse error
    /// because `use a::{};` has no useful semantics.
    fn parse_use_group(&mut self) -> Result<Vec<UseItem>, ParseError> {
        self.expect(Token::LBrace)?;
        if self.check(&Token::RBrace) {
            return Err(self.error("Empty `{}` group in use declaration"));
        }
        let mut items = Vec::new();
        loop {
            items.push(self.parse_use_item()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
            // Trailing comma is allowed: `use a::{X,};`.
            if self.check(&Token::RBrace) {
                break;
            }
        }
        self.expect(Token::RBrace)?;
        Ok(items)
    }

    fn parse_use_item(&mut self) -> Result<UseItem, ParseError> {
        let segment = self.parse_path_segment()?;
        if !self.match_token(&Token::ColonColon) {
            // Leaf with optional alias: `name` or `name as alias`.
            let alias = if self.match_token(&Token::As) {
                Some(self.expect_identifier()?)
            } else {
                None
            };
            let span = segment.span.merge(self.previous_span());
            return Ok(UseItem::Leaf {
                name: segment.name,
                alias,
                span,
            });
        }

        // `segment :: tail` — parse the tail as either a nested
        // `{…}` group or a single leaf. Deeper chains like
        // `a::b::c` inside a group are not accepted at Phase 1 of
        // the migration — they can be rewritten as an outer path +
        // one nesting level, and the roadmap's Phase 3 will lift
        // this limitation when sema starts consuming `UseDecl`.
        let tree = if self.check(&Token::LBrace) {
            UseTree::Group(self.parse_use_group()?)
        } else {
            let inner = self.parse_path_segment()?;
            if self.check(&Token::ColonColon) {
                return Err(self.error(
                    "Nested paths deeper than one level inside a `{ … }` group \
                     are not yet supported — hoist the outer segments into the \
                     path prefix",
                ));
            }
            let alias = if self.match_token(&Token::As) {
                Some(self.expect_identifier()?)
            } else {
                None
            };
            let span = inner.span.merge(self.previous_span());
            UseTree::Leaf {
                name: inner.name,
                alias,
                span,
            }
        };
        Ok(UseItem::Nested { segment, tree })
    }
}
