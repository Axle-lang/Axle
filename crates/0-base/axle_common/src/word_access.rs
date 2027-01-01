//! The word-access intrinsics: a 16-, 32- or 64-bit integer read out of, or
//! written into, a byte buffer at a byte index, in a stated byte order.
//!
//! One table for the three places that name them — the surface name a program
//! calls (`getU32BE`), the internal builtin it lowers to (`word_get_u32_be`),
//! and the lowering codegen registers under that builtin — so a row cannot be
//! added to one and forgotten in another.
//!
//! The **guard** is part of the identity. A checked access traps unless its
//! whole span lies in the buffer; an unchecked one (`getU32BEUnchecked`,
//! confined to `unsafe`) carries the caller's assertion instead, and it is also
//! what a sema pass rewrites a checked access to once it has proved the span —
//! a guard is a property of the call, not of the codegen that emits it.

use crate::word::{ByteOrder, WordWidth};

use ByteOrder::{Big, Little};
use WordGuard::{Checked, Unchecked};
use WordOp::{Get, Set};
use WordWidth::{W16, W32, W64};

/// The position of the buffer among the arguments of a word builtin: the buffer, the byte
/// index, the length of the buffer, then the value a [`WordOp::Set`] writes.
pub const BUFFER_ARGUMENT: usize = 0;

/// The position of the length of the buffer, a second read of [`BUFFER_ARGUMENT`].
pub const LENGTH_ARGUMENT: usize = 2;

/// Whether the access reads or writes the word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WordOp {
    /// Reads the word out of the buffer.
    Get,
    /// Writes a value's bytes into the buffer.
    Set,
}

/// Whether the access checks its span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WordGuard {
    /// Traps unless every byte of the word lies in the buffer.
    Checked,
    /// Carries a proof or an assertion that it does.
    Unchecked,
}

/// One word intrinsic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WordAccess {
    /// Read or write.
    pub op: WordOp,
    /// How many bytes the word spans.
    pub width: WordWidth,
    /// The order those bytes are laid out in.
    pub order: ByteOrder,
    /// Whether the span is checked against the buffer.
    pub guard: WordGuard,
}

/// One row of the table: the access, the name a program calls it by, and the
/// builtin it lowers to.
pub struct WordIntrinsic {
    /// What the call does.
    pub access: WordAccess,
    /// The name a program calls (`getU32BE`).
    pub surface: &'static str,
    /// The internal builtin it lowers to (`word_get_u32_be`).
    pub builtin: &'static str,
}

const fn row(
    op: WordOp,
    width: WordWidth,
    order: ByteOrder,
    guard: WordGuard,
    surface: &'static str,
    builtin: &'static str,
) -> WordIntrinsic {
    WordIntrinsic {
        access: WordAccess {
            op,
            width,
            order,
            guard,
        },
        surface,
        builtin,
    }
}

/// Every word intrinsic.
pub const WORD_INTRINSICS: [WordIntrinsic; 24] = [
    row(Get, W16, Little, Checked, "getU16LE", "word_get_u16_le"),
    row(Get, W16, Big, Checked, "getU16BE", "word_get_u16_be"),
    row(Get, W32, Little, Checked, "getU32LE", "word_get_u32_le"),
    row(Get, W32, Big, Checked, "getU32BE", "word_get_u32_be"),
    row(Get, W64, Little, Checked, "getU64LE", "word_get_u64_le"),
    row(Get, W64, Big, Checked, "getU64BE", "word_get_u64_be"),
    row(Set, W16, Little, Checked, "setU16LE", "word_set_u16_le"),
    row(Set, W16, Big, Checked, "setU16BE", "word_set_u16_be"),
    row(Set, W32, Little, Checked, "setU32LE", "word_set_u32_le"),
    row(Set, W32, Big, Checked, "setU32BE", "word_set_u32_be"),
    row(Set, W64, Little, Checked, "setU64LE", "word_set_u64_le"),
    row(Set, W64, Big, Checked, "setU64BE", "word_set_u64_be"),
    row(
        Get,
        W16,
        Little,
        Unchecked,
        "getU16LEUnchecked",
        "word_get_u16_le_unchecked",
    ),
    row(
        Get,
        W16,
        Big,
        Unchecked,
        "getU16BEUnchecked",
        "word_get_u16_be_unchecked",
    ),
    row(
        Get,
        W32,
        Little,
        Unchecked,
        "getU32LEUnchecked",
        "word_get_u32_le_unchecked",
    ),
    row(
        Get,
        W32,
        Big,
        Unchecked,
        "getU32BEUnchecked",
        "word_get_u32_be_unchecked",
    ),
    row(
        Get,
        W64,
        Little,
        Unchecked,
        "getU64LEUnchecked",
        "word_get_u64_le_unchecked",
    ),
    row(
        Get,
        W64,
        Big,
        Unchecked,
        "getU64BEUnchecked",
        "word_get_u64_be_unchecked",
    ),
    row(
        Set,
        W16,
        Little,
        Unchecked,
        "setU16LEUnchecked",
        "word_set_u16_le_unchecked",
    ),
    row(
        Set,
        W16,
        Big,
        Unchecked,
        "setU16BEUnchecked",
        "word_set_u16_be_unchecked",
    ),
    row(
        Set,
        W32,
        Little,
        Unchecked,
        "setU32LEUnchecked",
        "word_set_u32_le_unchecked",
    ),
    row(
        Set,
        W32,
        Big,
        Unchecked,
        "setU32BEUnchecked",
        "word_set_u32_be_unchecked",
    ),
    row(
        Set,
        W64,
        Little,
        Unchecked,
        "setU64LEUnchecked",
        "word_set_u64_le_unchecked",
    ),
    row(
        Set,
        W64,
        Big,
        Unchecked,
        "setU64BEUnchecked",
        "word_set_u64_be_unchecked",
    ),
];

/// The intrinsic a program calls `surface`.
pub fn by_surface(surface: &str) -> Option<&'static WordIntrinsic> {
    WORD_INTRINSICS.iter().find(|w| w.surface == surface)
}

/// The intrinsic whose builtin is named `builtin`.
pub fn by_builtin(builtin: &str) -> Option<&'static WordIntrinsic> {
    WORD_INTRINSICS.iter().find(|w| w.builtin == builtin)
}

/// The intrinsic that performs `access`.
pub fn of(access: WordAccess) -> Option<&'static WordIntrinsic> {
    WORD_INTRINSICS.iter().find(|w| w.access == access)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Each access appears once, under names that appear once.
    #[test]
    fn test_word_intrinsics_rows_are_distinct() {
        let accesses: HashSet<_> = WORD_INTRINSICS.iter().map(|w| w.access).collect();
        let surfaces: HashSet<_> = WORD_INTRINSICS.iter().map(|w| w.surface).collect();
        let builtins: HashSet<_> = WORD_INTRINSICS.iter().map(|w| w.builtin).collect();
        assert_eq!(accesses.len(), WORD_INTRINSICS.len());
        assert_eq!(surfaces.len(), WORD_INTRINSICS.len());
        assert_eq!(builtins.len(), WORD_INTRINSICS.len());
    }

    /// The checked twin of every unchecked access exists, which is what a pass
    /// proving a span rewrites between.
    #[test]
    fn test_word_intrinsics_every_access_has_both_guards() {
        for w in &WORD_INTRINSICS {
            for guard in [Checked, Unchecked] {
                assert!(of(WordAccess { guard, ..w.access }).is_some());
            }
        }
    }
}
