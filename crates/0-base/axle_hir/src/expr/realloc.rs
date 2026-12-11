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
//! (`axle_sema_passes::hir_passes::idioms::realloc_idiom`) is the sole writer and discharges
//! every obligation before stamping: the copy carries a prefix at the same
//! offsets, the free releases the block and nothing inside it, and the
//! allocation sits in a tier the C allocator owns. Whether that prefix fits
//! both buffers is either proven or checked ([`CopyBounds`]): a copy whose
//! accesses were guarded keeps its guard, as one comparison in front of the
//! `realloc`. A consumer reads the fields and re-derives none of it.
//!
//! Both payload expressions belong to the **enclosing body**, so a walker
//! descends into them as it does any other child: skipping them would leave an
//! id-remap or a reference validation blind to a live subtree.

use crate::expr::{HirExpr, HirNewArray};

/// The buffer a [`super::HirNewArray`] supersedes — present only where the
/// surrounding malloc / copy / free really is one `realloc`.
///
/// Deliberately **not** `Serialize` / `Deserialize`: its sole holder
/// ([`super::HirNewArray::supersedes`]) is `#[serde(skip)]` because the
/// payload names node ids of a body that monomorphisation renumbers. Deriving
/// the traits anyway would advertise a stamp that may travel, which is the one
/// thing this fact must never do.
#[derive(Debug, Clone)]
pub struct HirReallocSource {
    /// The buffer being replaced, as the expression that names it.
    ///
    /// Evaluated **once**, by the `realloc` that consumes it: the merged call
    /// releases the block, so a second evaluation would pass a dangling
    /// pointer. The recogniser only accepts a pure place read, so evaluating it
    /// here rather than at the original free site observes the same buffer.
    pub old: Box<HirExpr>,

    /// How many elements the copy this replaces preserved.
    ///
    /// `realloc` keeps `min(old, new)` bytes on its own, so a [`CopyBounds::Proven`]
    /// copy needs nothing more from it: it is the witness for why dropping the
    /// copy is sound. A [`CopyBounds::Checked`] copy is evaluated at the
    /// allocation, where the recogniser proved it has the value it had at the
    /// copy, and its guard compares it to both lengths.
    pub preserved: Box<HirExpr>,

    /// Whether the copy's accesses were proven inside both buffers.
    pub copy_bounds: CopyBounds,
}

impl HirNewArray {
    /// Whether this allocation stands for a growth copy whose accesses were not
    /// proven inside both buffers, so a guard runs in front of the `realloc`.
    pub fn guards_its_growth_copy(&self) -> bool {
        self.supersedes
            .as_ref()
            .is_some_and(|source| source.copy_bounds == CopyBounds::Checked)
    }
}

/// Whether the copy a `realloc` replaces was proven inside both buffers, or
/// guarded.
///
/// A guarded copy aborts at the first index past either buffer; `realloc`
/// aborts on nothing. So a `Checked` copy keeps its guard: before the
/// `realloc`, a count past either length aborts exactly where the loop would
/// have, and a count within both copies exactly what the loop copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyBounds {
    /// Every access was proven in bounds (or waived by its author).
    Proven,
    /// An access carried a guard, which the `realloc` carries in its stead.
    Checked,
}
