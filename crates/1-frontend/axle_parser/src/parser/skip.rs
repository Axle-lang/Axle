//! What is left of a malformed statement or type member, skipped by one engine.
//!
//! Pipeline role: a refused construct leaves the cursor in the middle of itself.
//! The body around it resumes on the next construct, so one mistake earns one
//! error and the declarations after it are still read.
//!
//! Entry: the token the refused construct begins at. Exit: the cursor is on the
//! next construct, on the `}` of the enclosing body, or at the end of input, and
//! at least one token was consumed unless it was already on that `}`.

use axle_lexer::Token;

use super::Parser;

impl Parser {
    /// Drop the rest of the malformed statement that begins at token `start`,
    /// inside a block, and leave the cursor on the next statement or on the
    /// block's own `}`.
    ///
    /// Unlike [`Self::synchronize`] (which resyncs to a top-level
    /// declaration for `parse_program`), this keeps recovery local to the
    /// block: see [`Self::skip_construct_from`].
    pub(crate) fn synchronize_in_block(&mut self, start: usize) {
        self.skip_construct_from(start, Self::at_block_item_start);
    }

    /// Whether the current token can begin a block item — the resync
    /// target set for [`Self::synchronize_in_block`]. Covers
    /// variable-declaration starts (`let` / `const` / type-led /
    /// identifier-led, via [`Self::is_variable_decl_start`]) plus every
    /// statement-leading keyword and block opener.
    fn at_block_item_start(&self) -> bool {
        if self.is_variable_decl_start() {
            return true;
        }
        matches!(
            self.peek(),
            Token::Fn
                | Token::Class
                | Token::Struct
                | Token::Trait
                | Token::Enum
                | Token::TypeAlias
                | Token::If
                | Token::For
                | Token::While
                | Token::Do
                | Token::Match
                | Token::Return
                | Token::Throw
                | Token::Try
                | Token::Break
                | Token::Continue
                | Token::Defer
                | Token::Synchronized
                | Token::Drop
                | Token::Super
                | Token::SelfKw
                | Token::Unsafe
                | Token::LBrace
                | Token::At
        )
    }

    /// Drop the rest of the malformed member that begins at token `start`, inside
    /// a type body (class / struct / enum / trait / `impl`), and leave the cursor
    /// on the next member or on the body's own `}`. The type-body analogue of
    /// [`Self::synchronize_in_block`].
    pub(crate) fn skip_type_member_from(&mut self, start: usize) {
        self.skip_construct_from(start, Self::starts_type_member);
    }

    /// Whether the `}` just read closed a literal, whose statement goes on, rather
    /// than a body.
    fn continues_after_brace(&self) -> bool {
        matches!(
            self.peek(),
            Token::Semicolon | Token::Comma | Token::Dot | Token::RParen | Token::RBracket
        )
    }

    /// Consume what is left of the refused construct that begins at token
    /// `start`. It ends at its `;`, at the `}` of its body, or before a token
    /// that `starts_next` recognises: the construct may lack its `;`.
    ///
    /// The refusal may have stopped inside a parameter list or a literal, where
    /// the tokens left still look like the start of something. Resuming on one
    /// of them would earn an error apiece for one mistake, so what is open since
    /// `start` is closed first.
    ///
    /// The `}` of the enclosing body is never consumed: the closing `expect`
    /// would fail and discard the whole body, and with it every reference to
    /// what it declares.
    fn skip_construct_from(&mut self, start: usize, starts_next: fn(&Self) -> bool) {
        let mut open = OpenBrackets::default();
        for at in start..self.pos.min(self.tokens.len()) {
            open.read(&self.tokens[at].token);
        }
        if self.pos == start && !self.check(&Token::RBrace) {
            open.read(self.peek());
            self.advance();
        }

        while !self.is_at_end() {
            if open.braces == 0 && self.check(&Token::RBrace) {
                return;
            }
            if open.is_empty() && starts_next(self) {
                return;
            }
            open.read(self.peek());
            let ends_a_statement = self.check(&Token::Semicolon);
            let closes_a_body = self.check(&Token::RBrace);
            self.advance();
            let ends_construct =
                ends_a_statement || (closes_a_body && !self.continues_after_brace());
            if ends_construct && open.braces == 0 {
                return;
            }
        }
    }

    /// Whether the current token can only begin a member: a modifier, `fn`,
    /// `drop`, an annotation, or a name its type, its parameters or its value
    /// follows. A name alone is not one: it may be the type of the member being
    /// skipped.
    fn starts_type_member(&self) -> bool {
        match self.peek() {
            Token::Drop
            | Token::Fn
            | Token::Pub
            | Token::Static
            | Token::Extern
            | Token::Const
            | Token::Readonly
            | Token::At => true,
            Token::Identifier(_) => matches!(
                self.peek_ahead(1),
                Token::Colon | Token::LParen | Token::Assign
            ),
            _ => false,
        }
    }
}

/// The brackets a skipped construct has opened and not closed.
#[derive(Debug, Default)]
struct OpenBrackets {
    /// `{`. Counted apart: an unclosed `(` must not make the `}` that closes
    /// the enclosing body look nested.
    braces: usize,
    /// `(` and `[`.
    groups: usize,
}

impl OpenBrackets {
    fn read(&mut self, token: &Token) {
        match token {
            Token::LBrace => self.braces += 1,
            Token::RBrace => self.braces = self.braces.saturating_sub(1),
            Token::LParen | Token::LBracket => self.groups += 1,
            Token::RParen | Token::RBracket => self.groups = self.groups.saturating_sub(1),
            _ => {}
        }
    }

    fn is_empty(&self) -> bool {
        self.braces == 0 && self.groups == 0
    }
}
