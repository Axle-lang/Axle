//! [`HirReallocSource`] — the buffer an allocation supersedes.
//!
//! A growable container reallocates by hand: bind the old buffer, allocate a
//! bigger one, copy the live prefix across, free the old one. That is `realloc`
//! spelled out over four statements, and nothing in the HIR said so — each piece
//! read as an unrelated allocation, loop and free, so every consumer had to take
//! them at face value.
//!
//! Stamping the relationship makes the *pair* the fact: this allocation replaces
//! that buffer. Codegen can then hand both to `realloc`, which extends the block
//! in place whenever the allocator can — deleting the copy entirely rather than
//! merely making it cheaper.
//!
//! **What the stamp asserts, and who owes it.** The recogniser
//! (`axle_sema::hir_passes::realloc_idiom`) is the sole writer and discharges
//! every obligation before stamping: the copy preserves a prefix that fits in
//! the old buffer, the free releases the block and nothing inside it, and the
//! allocation sits in a tier the C allocator owns. A consumer reads the field
//! and re-derives none of it.

use crate::expr::HirExpr;

/// The buffer a [`super::HirMallocArray`] supersedes — present only where the
/// surrounding malloc / copy / free really is one `realloc`.
///
/// Deliberately **not** `Serialize` / `Deserialize`: its sole holder
/// ([`super::HirMallocArray::supersedes`]) is `#[serde(skip)]` because the
/// payload names node ids of a body that monomorphisation renumbers. Deriving
/// the traits anyway would advertise a stamp that may travel, which is the one
/// thing this fact must never do.
#[derive(Debug, Clone)]
pub struct HirReallocSource {
    /// The buffer being replaced, as the expression that names it.
    ///
    /// Evaluated **once**, by the `realloc` that consumes it — the free that
    /// used to follow is gone, so a second evaluation would pass a dangling
    /// pointer. The recogniser only accepts a pure place read, so evaluating it
    /// here rather than at the original free site observes the same buffer.
    pub old: Box<HirExpr>,

    /// How many elements the copy this replaces preserved.
    ///
    /// Not an input to the emission — `realloc` keeps `min(old, new)` bytes on
    /// its own — but the witness for why dropping the copy is sound, kept so the
    /// claim can be re-checked rather than trusted. `axle_sema`'s invariant
    /// suite reads it.
    pub preserved: Box<HirExpr>,
}
