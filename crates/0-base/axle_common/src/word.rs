//! A machine word as memory holds it: how many bytes it spans, and the order
//! they are laid out in.
//!
//! The mechanism half of the word accesses — a vocabulary any back end reads,
//! naming no language. Which accesses Axle offers, and under which names, is
//! [`crate::word_access`]'s.

use crate::IntBits;

/// The width of a machine word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WordWidth {
    /// Two bytes.
    W16,
    /// Four bytes.
    W32,
    /// Eight bytes.
    W64,
}

impl WordWidth {
    /// The bits the word holds.
    pub const fn bits(self) -> u32 {
        match self {
            WordWidth::W16 => 16,
            WordWidth::W32 => 32,
            WordWidth::W64 => 64,
        }
    }

    /// The bytes the word spans in the buffer.
    pub const fn bytes(self) -> u32 {
        self.bits() / 8
    }

    /// The integer width the word loads as.
    pub const fn int_bits(self) -> IntBits {
        match self {
            WordWidth::W16 => IntBits::B16,
            WordWidth::W32 => IntBits::B32,
            WordWidth::W64 => IntBits::B64,
        }
    }
}

/// The order a word's bytes are laid out in memory — an access's, or a
/// target's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ByteOrder {
    /// Least significant byte first.
    Little,
    /// Most significant byte first.
    Big,
}
