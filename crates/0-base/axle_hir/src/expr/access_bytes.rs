//! Which accesses may say what their bytes hold.
//!
//! A `ptr<T>` is the language's reinterpretation tool: the pointee type is how
//! this access *reads* the bytes, not a claim about what is stored there. So
//! an access reached through one promises nothing — neither the alias class
//! (`axle_codegen`'s `!tbaa`, whose tree is flat, so two leaves are always
//! told they are disjoint) nor the natural alignment of an address the program
//! computed as a byte offset — unless sema proved it.
//!
//! The verdict is an [`AccessBytes`] stamped on every field and index access,
//! read and write, by `axle_sema::hir_analyses::access_bytes`; codegen reads
//! the stamp. A store tagged `i32` that a byte load is told cannot see it is
//! the miscompile this rule exists for, and it takes only one of the two
//! halves to be wrong.
//!
//! The one thing a raw access may still state is an alignment *proven* for its
//! address ([`ProvenAlign`]). Two sources prove one without the target's record
//! layout: `HirType::loaded_pointer_alignment` (a `Shared<T>` handle points into
//! a block the shared allocator aligns) and a scalar binding's own width (its
//! slot is laid out at that alignment). A pointer reinterpretation carries the
//! proof through unchanged, `&x` is the address of `x`'s slot, and an index
//! narrows it by the element's own alignment — `p[i]` is `p + i·sizeof(T)`, and
//! `sizeof(T)` is a multiple of `alignof(T)`, so the step lands on that boundary
//! for every `i`. A field's byte offset is the target's layout, which sema does
//! not own, so a field access through a raw pointer states no alignment. That
//! claim is a fact about the address, not about the bytes' type, so it rides on
//! [`AccessBytes::ReinterpretedAligned`] and leaves the alias class and the
//! value range unstated.
//!
//! Which way conservative runs: towards **stating nothing**, which is why that
//! is the default a node carries until the analysis stamps it. A false
//! `Reinterpreted` costs an optimisation on one access; a false `Declared` is
//! a store the optimiser may drop, and an overstated [`ProvenAlign`] is a
//! misaligned access the optimiser is entitled to assume away.

use axle_common::limits;

use super::HirLValue;

/// An alignment, in bytes, that sema proved for the address of one raw access.
///
/// Alignment 1 is not a variant: it is what every address has, and an access
/// that proves nothing carries [`AccessBytes::Reinterpreted`] instead. The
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

/// What an access may claim about the bytes it touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AccessBytes {
    /// The address holds the Axle type the access names: it may carry an
    /// alias tag, a value range and its type's natural alignment.
    Declared,
    /// The bytes were reached through a raw pointer and may be read under
    /// another type: the access states nothing about them.
    #[default]
    Reinterpreted,
    /// As [`Self::Reinterpreted`], and the address is proven to be a multiple
    /// of the carried alignment. Nothing else is claimed: no alias tag, no
    /// value range, no definedness.
    ReinterpretedAligned(ProvenAlign),
}

impl AccessBytes {
    /// Whether the bytes were reached through a raw pointer, whatever is
    /// proven about the address.
    pub fn is_reinterpreted(self) -> bool {
        match self {
            AccessBytes::Declared => false,
            AccessBytes::Reinterpreted | AccessBytes::ReinterpretedAligned(_) => true,
        }
    }
}

impl HirLValue {
    /// What a write here may claim about the bytes it lands in.
    ///
    /// A projection reads its stamp. `*p = v` states nothing whatever `p` is,
    /// where the read side asks the operand's type: a write through a typed
    /// pointer is a store that could be tagged and is not, which costs an
    /// optimisation and states nothing false — an untagged store is one LLVM
    /// assumes may touch anything, so it blocks a forwarding the read's tag
    /// would have allowed, and the reverse pairing is the one that deletes a
    /// write. A named slot holds the type it was declared at.
    pub fn access_bytes(&self) -> AccessBytes {
        match self {
            HirLValue::Field { bytes, .. } | HirLValue::Index { bytes, .. } => *bytes,
            HirLValue::Deref(_) => AccessBytes::Reinterpreted,
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => AccessBytes::Declared,
        }
    }
}
