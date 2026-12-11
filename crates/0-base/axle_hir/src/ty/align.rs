//! An alignment sema proved for an address.

use axle_common::limits;

/// An alignment, in bytes, that sema proved for the address of one raw access.
///
/// Alignment 1 is not a variant: it is what every address has, and an access
/// that proves nothing carries [`crate::AccessBytes::Reinterpreted`] instead. The
/// largest variant is the alignment the `malloc`-family tiers guarantee
/// (`axle_common::limits::ALLOCATION_ALIGN`), which is as far as any proof can
/// reach because no source of alignment sema can see is wider. The arena bump
/// is not one of those tiers: it aligns to each object's own ABI alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ProvenAlign {
    /// A multiple of 2 bytes.
    Two,
    /// A multiple of 4 bytes.
    Four,
    /// A multiple of 8 bytes.
    Eight,
    /// A multiple of 16 bytes.
    Sixteen,
}

const _: () = assert!(ProvenAlign::Sixteen.bytes() == limits::ALLOCATION_ALIGN);

impl ProvenAlign {
    /// The alignment in bytes — the table [`Self::exponent`] derives from.
    pub const fn bytes(self) -> u32 {
        match self {
            ProvenAlign::Two => 2,
            ProvenAlign::Four => 4,
            ProvenAlign::Eight => 8,
            ProvenAlign::Sixteen => 16,
        }
    }

    /// The alignment as a power of two: the alignment is `2^exponent` bytes.
    ///
    /// Derived from [`Self::bytes`] rather than tabled beside it: the value is a
    /// power of two by construction, so its exponent is the trailing-zero count,
    /// and a second table would be a second place to change per variant.
    pub const fn exponent(self) -> u32 {
        self.bytes().trailing_zeros()
    }

    /// The claim for an alignment of `bytes`, or `None` when it is 1 (every
    /// address) or not one this type can state.
    ///
    /// The inverse of [`Self::bytes`] and left as its own `match`: deriving it
    /// would mean enumerating the four variants a second time to search them,
    /// trading a table that cannot silently lose a value for a list that can.
    pub const fn from_bytes(bytes: u32) -> Option<ProvenAlign> {
        match bytes {
            2 => Some(ProvenAlign::Two),
            4 => Some(ProvenAlign::Four),
            8 => Some(ProvenAlign::Eight),
            16 => Some(ProvenAlign::Sixteen),
            _ => None,
        }
    }
}
