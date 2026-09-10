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

use axle_ast::{Declaration, DeclarationKind, ExternAbi};
use axle_lexer::Token;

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
        abi: ExternAbi,
    ) -> Result<axle_ast::DeclarationKind, ParseError> {
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;
        let return_type = if self.match_token(&Token::Colon) {
            self.parse_type()?
        } else {
            axle_ast::AxleType::Void
        };
        self.expect(Token::Semicolon)?;
        Ok(axle_ast::DeclarationKind::Function(
            axle_ast::FunctionDecl {
                extern_from: None,
                name,
                params,
                return_type,
                body: axle_ast::Block::empty(self.previous_span()),
                throws: Vec::new(),
                is_synchronized: false,
                is_async: false,
                extern_link: Some(axle_ast::ExternLink::Import(abi)),
                is_inline: false,
                is_static: false,
                generic_params,
                annotations: Vec::new(),
                // No marker is written on a block member; the rung the author
                // wrote sits on the `extern` block's own declaration.
                visibility: axle_ast::Visibility::Private,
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

    /// Parse `extern "<abi>" from "<lib>" { fn …; fn …; }`.
    ///
    /// Expands to exactly the declarations the long form produces — each
    /// inner `fn` is an import under the block's ABI — plus the library
    /// name, which is the one thing the long form cannot say. Sharing the
    /// expansion rather than a second declaration path is what keeps the
    /// block sugar: anything sema knows about an `extern "C" fn` it knows
    /// about one written here, because they are the same node.
    ///
    /// # Errors
    /// A malformed ABI or library string, or an inner item that is not a
    /// body-less `fn`.
    pub(crate) fn parse_extern_block(&mut self) -> Result<(Vec<Declaration>, String), ParseError> {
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
            let start = self.current_span();
            let id = self.next_id();
            let annotations = self.parse_annotations()?;
            // Every member is a `fn`, and the marker is the block's — so it
            // is not written again on each line, which is the repetition
            // the block exists to remove.
            self.expect(Token::Fn)?;
            let kind = self.parse_extern_block_member(abi)?;
            let mut decl = Declaration::new(kind, start.merge(self.previous_span()), id);
            decl.annotations = annotations;
            if let DeclarationKind::Function(f) = &mut decl.kind {
                f.annotations.clone_from(&decl.annotations);
                // The library the block named, kept per declaration so the
                // desugaring is reversible: a formatter that could not tell
                // which block a declaration came from would print the long
                // form and drop the name, which is the link line's only
                // source.
                f.extern_from = Some(lib.clone());
            }
            decls.push(decl);
        }
        self.expect(Token::RBrace)?;
        Ok((decls, lib))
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
