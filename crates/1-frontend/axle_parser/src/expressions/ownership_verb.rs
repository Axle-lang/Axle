//! The ownership verbs as the parser reads them.
//!
//! Entry: a word. Exit: the verb it names, and the expression kind that wraps an
//! operand in it; a word that is not a verb is `None`, so the dispatch has no
//! arm that could turn an unknown word into one.
//!
//! `own` is the one verb that is not a word: it is reserved for the parameter
//! prefix, so it reaches the expression parser as its own token.

use axle_ast::{Expression, ExpressionKind};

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
}

impl OwnershipVerb {
    /// The verb `word` spells when it is an identifier. `own` is absent: the
    /// lexer never yields it as one.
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
        }
    }
}
