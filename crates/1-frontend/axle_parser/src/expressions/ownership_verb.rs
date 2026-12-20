//! The ownership verbs as the parser reads them.
//!
//! Entry: a word. Exit: the verb it names, and the expression kind that wraps an
//! operand in it; a word that is not a verb is `None`, so the dispatch has no
//! arm that could turn an unknown word into one.
//!
//! `own` and `mut` are the verbs that are not words: both are reserved for the
//! parameter prefix, so they reach the expression parser as their own tokens.

use axle_ast::expression::{Expression, ExpressionKind, PREFIX_BINDING_POWER};
use axle_ast::Span;
use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

/// The words that move a value between ownership tiers, duplicate it, or hand
/// it to a new owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnershipVerb {
    Share,
    Unshare,
    Downgrade,
    Upgrade,
    Copy,
    Own,
    Mut,
}

impl OwnershipVerb {
    /// The verb `word` spells when it is an identifier. `own` and `mut` are
    /// absent: the lexer never yields them as one.
    pub(super) fn from_word(word: &str) -> Option<Self> {
        match word {
            "share" => Some(Self::Share),
            "unshare" => Some(Self::Unshare),
            "downgrade" => Some(Self::Downgrade),
            "upgrade" => Some(Self::Upgrade),
            "copy" => Some(Self::Copy),
            _ => None,
        }
    }

    pub(super) fn wrap(self, operand: Box<Expression>) -> ExpressionKind {
        match self {
            Self::Share => ExpressionKind::Share(operand),
            Self::Unshare => ExpressionKind::Unshare(operand),
            Self::Downgrade => ExpressionKind::Downgrade(operand),
            Self::Upgrade => ExpressionKind::Upgrade(operand),
            Self::Copy => ExpressionKind::Copy(operand),
            Self::Own => ExpressionKind::Own(operand),
            Self::Mut => ExpressionKind::Mutable(operand),
        }
    }
}

impl Parser {
    /// The ownership verb `name` spells, when it is used as one: `share`,
    /// `unshare`, `downgrade`, `upgrade` or `copy` followed directly by the
    /// start of an operand (a name, `new`, `self` or `ptr`).
    ///
    /// Two adjacent operand starts with no operator between them are not an
    /// expression in any other reading, so this takes no valid program from a
    /// name that merely looks like a verb: `upgrade(x)`, `upgrade.n`,
    /// `upgrade[0]`, `upgrade + 1` and a bare `upgrade` keep their ordinary
    /// meaning.
    pub(super) fn at_ownership_verb(&self, name: &str) -> Option<OwnershipVerb> {
        let verb = OwnershipVerb::from_word(name)?;
        matches!(
            self.peek_ahead(1),
            Token::Identifier(_) | Token::New | Token::SelfKw | Token::Ptr
        )
        .then_some(verb)
    }

    /// Whether the cursor is on an ownership verb with its operand after it,
    /// which is a statement that starts with an expression and not with a
    /// declaration.
    pub(crate) fn at_ownership_verb_here(&self) -> bool {
        matches!(self.peek(), Token::Identifier(name) if self.at_ownership_verb(&name).is_some())
    }

    /// Parse an ownership verb and its operand. The operand binds like a
    /// unary operator's: postfix (`.`, `[]`, a call) is part of it, binary
    /// operators are not.
    pub(super) fn parse_ownership_verb(
        &mut self,
        verb: OwnershipVerb,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let operand = Box::new(self.parse_expression_bp(PREFIX_BINDING_POWER)?);
        Ok(self.make_expr(verb.wrap(operand), start.merge(self.previous_span())))
    }
}
