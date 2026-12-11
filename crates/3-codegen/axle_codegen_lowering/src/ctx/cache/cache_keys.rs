//! Keys for the per-block CSE caches on
//! [`super::block_cache_state::BlockCaches`]: cast, arithmetic and GEP lookups.
//!
//! Every LLVM identity is an [`SsaId`] or an [`LlvmTypeId`], never a number: a
//! key is several identities side by side, the shape where a transposition
//! compiles and answers with the value computed for something else.
//!
//! **ABA safety.** An LLVM identity is the address the value is interned at,
//! and reusing it as a key is sound only because LLVM never recycles an SSA
//! value pointer *within one basic block* — and every cache here is cleared on
//! block rotation by
//! [`super::block_caches::BlockCacheRegistry::rotate_for_new_block`]. Any change
//! that lets an entry cross a block boundary must add a generation counter
//! beside the identity.

use std::mem::{self, Discriminant};

use axle_codegen_llvm_kernel::ir::{LlvmTypeId, SsaId};

/// Which widening a cast emitted.
///
/// The two produce different values from one source, so they must not share a
/// cache slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CastOp {
    /// The high bit fills the destination.
    SignExtend,
    /// Zeroes fill it; chosen for a provably non-negative GEP index.
    ZeroExtend,
}

/// Key for the per-block cast CSE cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CastCacheKey {
    pub op: CastOp,
    /// The cast source.
    pub src: SsaId,
    /// Destination integer width, in bits.
    pub dst_width: u32,
}

/// Key for the per-block arithmetic CSE cache.
///
/// `op_tag` is the compiler-generated discriminant of [`axle_hir_core::ops::ArithOp`] so
/// a new variant gets a fresh tag with no hand-kept table to fall behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ArithCacheKey {
    pub op_tag: Discriminant<axle_hir_core::ops::ArithOp>,
    pub lhs: SsaId,
    pub rhs: SsaId,
}

impl ArithCacheKey {
    pub(crate) fn for_op(op: axle_hir_core::ops::ArithOp, lhs: SsaId, rhs: SsaId) -> Self {
        Self {
            op_tag: mem::discriminant(&op),
            lhs,
            rhs,
        }
    }
}

/// What a GEP walks its base by.
///
/// Two different LLVM constructions with incomparable operands: the identity of
/// an index expression, or a literal position. Held as one number, a field
/// index `1` would alias an array index interned at address `1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GepIndex {
    /// An array index: the identity of the index expression.
    Value(SsaId),
    /// A struct or tuple field's position.
    Field(u32),
}

/// Key for the per-block GEP CSE cache. Two GEPs with the same key produce the
/// same SSA pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GepCacheKey {
    pub base: SsaId,
    pub index: GepIndex,
    pub elem_ty: LlvmTypeId,
    /// Distinct shapes share no entry even when the rest lines up.
    pub shape: GepShape,
    /// Distinct bounds claims share no entry either.
    pub bounds: GepBounds,
}

/// How many indices the GEP walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GepShape {
    /// The flat `[i]` shape of every other pointer wrapper.
    Flat,
    /// The two-index `[0, i]` shape fixed-length arrays use.
    Inline,
}

/// Whether the GEP claims `inbounds`.
///
/// A prefetch's address is emitted **without** it. The two are different
/// values for one base and index: sharing an entry would hand a hint the
/// stronger claim it deliberately does not make, or hand a real access the
/// weaker one and cost the folding `inbounds` buys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GepBounds {
    /// A real access: the address carries `inbounds`.
    Inbounds,
    /// A prefetch's address: no in-bounds claim.
    Hint,
}
