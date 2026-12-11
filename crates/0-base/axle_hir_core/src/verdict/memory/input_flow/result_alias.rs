//! Which input a function's result may name.
//!
//! A caller binding a call's result must know whether the result is storage it
//! now owns, an input it handed in under another name, or neither proven.
//! Reading it as owned when it is an input frees one value twice; reading it as
//! unrelated when it is an input lets the input's frame slot die under it.

/// What the result of a call names, as far as its callee was read.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ResultAlias {
    /// No walk read the function: a body the solve was not given. A reader
    /// keeps whatever it decides for a call it knows nothing about.
    #[default]
    Unread,
    /// Read, and nothing proven: the result may name any input, or a part of
    /// one.
    AnyInput,
    /// The result names no input: storage the caller now owns alone, or a
    /// value that carries no storage.
    NoInput,
    /// On every return path the result is the input at this position (the
    /// receiver is position 0 of a method), never a part of it.
    Input {
        /// The argument position, receiver included.
        index: usize,
    },
}

impl ResultAlias {
    /// The verdict of a function one path of which yields `self` and another
    /// `other`: equal answers survive, any disagreement is `AnyInput`.
    pub fn join(self, other: ResultAlias) -> ResultAlias {
        match self == other {
            true => self,
            false => ResultAlias::AnyInput,
        }
    }

    /// The input position the result is, whole, on every return path: the one
    /// verdict a caller can join to a name rather than withhold around.
    pub fn whole_input(self) -> Option<usize> {
        match self {
            ResultAlias::Input { index } => Some(index),
            ResultAlias::Unread | ResultAlias::AnyInput | ResultAlias::NoInput => None,
        }
    }
}
