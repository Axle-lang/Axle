//! The four ownership verbs as the parser reads them.
//!
//! Entry: a word. Exit: the verb it names, and the expression kind that wraps an
//! operand in it; a word that is not one of the four is `None`, so the dispatch
//! has no arm that could turn an unknown word into a verb.

use axle_ast::{Expression, ExpressionKind};

/// The four words that move a value between ownership tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnershipVerb {
    Share,
    Unshare,
    Downgrade,
    Upgrade,
}

impl OwnershipVerb {
    pub(super) fn from_word(word: &str) -> Option<Self> {
        match word {
            "share" => Some(Self::Share),
            "unshare" => Some(Self::Unshare),
            "downgrade" => Some(Self::Downgrade),
            "upgrade" => Some(Self::Upgrade),
            _ => None,
        }
    }

    pub(super) fn wrap(self, operand: Box<Expression>) -> ExpressionKind {
        match self {
            Self::Share => ExpressionKind::Share(operand),
            Self::Unshare => ExpressionKind::Unshare(operand),
            Self::Downgrade => ExpressionKind::Downgrade(operand),
            Self::Upgrade => ExpressionKind::Upgrade(operand),
        }
    }
}
