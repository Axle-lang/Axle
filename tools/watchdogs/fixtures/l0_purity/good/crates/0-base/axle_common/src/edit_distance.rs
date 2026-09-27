//! A mechanism module whose prose may name `crate::limits` — a comment is not
//! an import.

/// The widest distance still read as a typo.
pub const MAX_TYPO_DISTANCE: usize = 3;
