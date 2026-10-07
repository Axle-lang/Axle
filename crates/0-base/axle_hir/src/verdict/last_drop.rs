//! Whether a `RefcountDec` can be the decrement that frees its object.
//!
//! Carried by [`crate::HirExprKind::RefcountDec`]; written by `axle_sema`'s
//! `drop_insertion` from the release order of the frame about to emit it, read
//! by codegen's `alloc::refcount::dec`, which then emits the decrement alone.

use serde::{Deserialize, Serialize};

/// What the compiler proved about one decrement site's chance of reaching zero.
///
/// A strong count reaches zero at exactly one of the releases that decrement it.
/// A release that runs while another owner of the same object is released later
/// in the **same exit batch** cannot be that one: the other owner still holds
/// its share, so the count this decrement observes is at least two.
///
/// The default is the absence of a claim, because the mistake is asymmetric. A
/// site wrongly held [`LastDrop::RuledOut`] emits no last-drop test and no
/// release, so the object is never freed — a leak, reported by nothing. A site
/// wrongly held [`LastDrop::Possible`] keeps a diamond whose free arm is dead:
/// slower, and correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LastDrop {
    /// Nothing rules it out. The decrement, the last-drop test and the drop
    /// diamond are all emitted.
    #[default]
    Possible,
    /// Another release of the same object is emitted after this one, in the
    /// batch this frame exits with. The count is at least two here, so the
    /// last-drop arm is unreachable and only the decrement is emitted.
    RuledOut,
}
