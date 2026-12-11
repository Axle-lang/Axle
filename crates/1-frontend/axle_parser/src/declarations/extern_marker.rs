//! The `extern "<abi>"` marker — one parser for every position it is
//! written in.
//!
//! Pipeline role: consumes the marker that precedes a `fn`, a `struct`
//! or a `class` and answers which ABI it names. Entry: the cursor is on
//! the declaration's first token. Exit: the marker (and its ABI string)
//! are consumed when one was written, and the cursor sits on the
//! `fn` / `struct` / `class` keyword either way.
//!
//! The ABI string is **required**, not defaulted. `extern` alone would
//! read as "some foreign ABI, guess which", and the guess is exactly the
//! thing a call across the boundary cannot afford to get wrong; writing
//! it also means a second ABI needs no new syntax, only a new spelling.

use axle_ast::declaration::EmptyExternBlock;
use axle_ast::declaration::{
    Annotation, Declaration, DeclarationKind, ExternAbi, ExternBlockOrigin, ExternLink, Visibility,
};
use axle_ast::statement::Block;
use axle_ast::types::AxleType;
use axle_ast::Span;

use axle_lexer::Token;

use super::TopLevelItem;
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Consume a leading `extern "<abi>"` if one is written, and answer
    /// the ABI it names. `Ok(None)` means no marker was there — the
    /// ordinary Axle declaration.
    ///
    /// # Errors
    /// A marker with no string literal after it, or one naming an ABI
    /// this compiler has no calling convention for.
    pub(crate) fn parse_extern_marker(&mut self) -> Result<Option<ExternAbi>, ParseError> {
        if !self.match_token(&Token::Extern) {
            return Ok(None);
        }
        let Token::StringLiteral(spelling) = self.peek() else {
            return Err(
                self.error_hint(messages::ERR_EXTERN_ABI_MISSING, messages::HINT_EXTERN_ABI)
            );
        };
        self.advance();
        ExternAbi::from_spelling(&spelling)
            .map(Some)
            .ok_or_else(|| {
                self.error_hint(
                    &messages::extern_abi_unknown(&spelling),
                    messages::HINT_EXTERN_ABI,
                )
            })
    }

    /// Whether an `extern "<abi>"` marker sits at the cursor and is
    /// followed by `token` — the two-token lookahead the top-level
    /// declaration dispatcher needs to route `extern "C" struct` to the
    /// struct parser rather than the function one.
    ///
    /// Answers on shape alone and consumes nothing; the ABI string is
    /// validated by [`Self::parse_extern_marker`], at the one place that
    /// can phrase the diagnostic.
    pub(crate) fn extern_marker_precedes(&self, token: &Token) -> bool {
        matches!(self.peek(), Token::Extern)
            && matches!(self.peek_ahead(1), Token::StringLiteral(_))
            && self.peek_ahead(2) == *token
    }

    /// One member of an `extern` block: a body-less `fn` under the
    /// block's ABI. The `fn` keyword is already consumed.
    fn parse_extern_block_member(
        &mut self,
        start: Span,
        abi: ExternAbi,
    ) -> Result<axle_ast::declaration::DeclarationKind, ParseError> {
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;
        let return_clause_written = self.match_token(&Token::Colon);
        let return_type = if return_clause_written {
            self.parse_type()?
        } else {
            AxleType::Void
        };
        self.expect(Token::Semicolon)?;
        let extent = start.merge(self.previous_span());
        Ok(DeclarationKind::Function(
            axle_ast::declaration::FunctionDecl {
                extern_from: None,
                name,
                span: extent,
                params,
                return_type,
                return_clause_written,
                body: Block::empty(self.previous_span()),
                throws: Vec::new(),
                is_synchronized: false,
                is_async: false,
                extern_link: Some(ExternLink::Import(abi)),
                is_static: false,
                generic_params,
                annotations: Vec::new(),
                // No marker is written on a block member; the rung the author
                // wrote sits on the `extern` block's own declaration.
                visibility: Visibility::Private,
            },
        ))
    }

    /// Whether an `extern "<abi>" from "<lib>" {` block starts here.
    ///
    /// `from` is contextual — it is an ordinary identifier everywhere
    /// else — so it is recognised by position rather than reserved. One
    /// more reserved word costs every program that used the name; a
    /// lookahead costs this one function.
    pub(crate) fn at_extern_block(&self) -> bool {
        matches!(self.peek(), Token::Extern)
            && matches!(self.peek_ahead(1), Token::StringLiteral(_))
            && matches!(self.peek_ahead(2), Token::Identifier(ref w) if w == messages::EXTERN_FROM)
            && matches!(self.peek_ahead(3), Token::StringLiteral(_))
    }

    /// Parse `extern "<abi>" from "<lib>" { fn …; fn …; }`, the block's own
    /// `block_annotations` already consumed by the caller.
    ///
    /// Expands to exactly the declarations the long form produces, plus the
    /// library name each carries — so the block stays sugar: anything sema
    /// knows about an `extern "C" fn` holds for one written here.
    ///
    /// A block annotation is copied onto every member, ahead of its own:
    /// `@target(os = windows)` on the block selects each function, and with
    /// them the library. The member records how many annotations are the
    /// block's, so sema holds each layer to its own site.
    ///
    /// `start` is the block's first token — its first annotation, else the
    /// `extern` keyword — and with the closing `}` it bounds the block's
    /// [`ExternBlockOrigin::block`]. A block with no member has nothing to
    /// carry that origin, so it comes back as an [`EmptyExternBlock`] instead.
    ///
    /// # Errors
    /// A malformed ABI or library string, or an inner item that is not a
    /// body-less `fn`.
    pub(crate) fn parse_extern_block(
        &mut self,
        start: Span,
        block_annotations: Vec<Annotation>,
    ) -> Result<TopLevelItem, ParseError> {
        let abi = self
            .parse_extern_marker()?
            .ok_or_else(|| self.error(messages::ERR_EXTERN_ABI_MISSING))?;
        self.expect_identifier_value(messages::EXTERN_FROM)?;
        let Token::StringLiteral(lib) = self.peek() else {
            return Err(self.error_hint(
                messages::ERR_EXTERN_BLOCK_LIB_MISSING,
                messages::HINT_EXTERN_BLOCK_LIB,
            ));
        };
        self.advance();
        self.expect(Token::LBrace)?;

        let mut decls = Vec::new();
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let member_start = self.current_span();
            let id = self.next_id();
            let mut annotations = block_annotations.clone();
            annotations.extend(self.parse_annotations()?);
            // The marker is the block's, so a member spells only `fn`.
            self.expect(Token::Fn)?;
            let kind = self.parse_extern_block_member(member_start, abi)?;
            let mut decl = Declaration::new(kind, member_start.merge(self.previous_span()), id);
            decl.annotations = annotations;
            if let DeclarationKind::Function(f) = &mut decl.kind {
                f.annotations.clone_from(&decl.annotations);
            }
            decls.push(decl);
        }
        self.expect(Token::RBrace)?;
        let block = start.merge(self.previous_span());
        if decls.is_empty() {
            return Ok(TopLevelItem::EmptyExternBlock(EmptyExternBlock {
                abi,
                lib,
                annotations: block_annotations,
                span: block,
            }));
        }
        // Recorded per declaration so a formatter can reverse the sugar instead
        // of dropping the library, the link line's only source. Set once the
        // block has closed, since its span is not known before.
        for decl in &mut decls {
            if let DeclarationKind::Function(f) = &mut decl.kind {
                f.extern_from = Some(ExternBlockOrigin {
                    lib: lib.clone(),
                    block_annotation_count: block_annotations.len(),
                    block,
                });
            }
        }
        Ok(TopLevelItem::Declarations(decls))
    }

    /// The refusal for `native fn` / `native struct` / `native class`,
    /// or `None` when the cursor is not on that shape.
    ///
    /// `native` is an ordinary identifier, so the shape reaches the
    /// declaration parsers as a name where a declaration was expected
    /// and earns a message about statements at the top level — accurate
    /// about the token, useless about the cause. Naming the spelling
    /// that *is* the C boundary costs one lookahead and answers the
    /// question the reader actually has.
    pub(crate) fn retired_native_spelling(&self) -> Option<ParseError> {
        let Token::Identifier(word) = self.peek() else {
            return None;
        };
        if word != messages::RETIRED_NATIVE_SPELLING {
            return None;
        }
        matches!(self.peek_ahead(1), Token::Fn | Token::Struct | Token::Class).then(|| {
            self.error_hint(
                messages::ERR_NATIVE_IS_NOT_A_KEYWORD,
                messages::HINT_EXTERN_ABI,
            )
        })
    }
}
