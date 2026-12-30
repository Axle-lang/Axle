//! A native's result as the one word a `Future` settles with, and what becomes of
//! that word when nobody takes it.
//!
//! Entry: the native's own type. Exit: the widened word, and the release its row
//! carries, read off the type rather than guessed from an `i64`.

use crate::coro::types::ResultDrop;
use crate::marshal::AxleString;

/// A type a native's `Future` may settle with.
pub trait FutureWord {
    /// How the word is released when the future is given up instead of awaited.
    const UNCLAIMED: ResultDrop = ResultDrop::None;

    /// The word the awaiting frame narrows back to the native's type.
    fn into_word(self) -> i64;
}

impl FutureWord for () {
    fn into_word(self) -> i64 {
        0
    }
}

impl FutureWord for bool {
    fn into_word(self) -> i64 {
        i64::from(self)
    }
}

impl FutureWord for i32 {
    fn into_word(self) -> i64 {
        i64::from(self)
    }
}

impl FutureWord for i64 {
    fn into_word(self) -> i64 {
        self
    }
}

impl FutureWord for AxleString {
    const UNCLAIMED: ResultDrop = ResultDrop::String;

    fn into_word(self) -> i64 {
        self.into_raw_i64()
    }
}
