//! What a piece of text is, in the words of the legend.

use super::legend::{Mod, Tok};

/// A kind and its modifiers: all that decides a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Role {
    pub(super) kind: Tok,
    /// An OR of [`Mod::bit`].
    pub(super) modifiers: u32,
}

impl Role {
    /// A name that stands for a constant, wherever it is written.
    pub(super) const CONSTANT: Role = Role {
        kind: Tok::Variable,
        modifiers: Mod::Readonly.bit(),
    };

    /// `kind` with no modifier.
    pub(super) const fn of(kind: Tok) -> Self {
        Self { kind, modifiers: 0 }
    }

    /// The same role, `modifier` added.
    pub(super) const fn with(self, modifier: Mod) -> Self {
        Self {
            modifiers: self.modifiers | modifier.bit(),
            ..self
        }
    }

    /// The role of the name that introduces this one.
    pub(super) const fn declared(self) -> Self {
        self.with(Mod::Declaration)
    }
}

/// A role and the bytes of the file it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Painted {
    pub(super) start: u32,
    pub(super) end: u32,
    pub(super) role: Role,
}
