//! The ownership verbs as the parser reads them.
//!
//! Entry: a word. Exit: the verb it names, and the expression kind that wraps an
//! operand in it; a word that is not a verb is `None`, so the dispatch has no
//! arm that could turn an unknown word into one.
//!
//! `own` and `mut` are the verbs that are not words: both are reserved for the
//! parameter prefix, so they reach the expression parser as their own tokens.

use axle_ast::expression::{Expression, ExpressionKind};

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
