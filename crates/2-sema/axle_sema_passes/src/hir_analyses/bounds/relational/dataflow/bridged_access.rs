//! The `recv.get(i)` / `recv.set(i, v)` shaped call: the slot access it bridges
//! to, and where its index sits.
//!
//! Entry: a call site the CFG build recorded. Exit: the obligation the solved
//! state is asked, `None` for a call of another shape.

use axle_sema_kernel::bounds::{Bound, Index, Obligation};

use crate::hir_analyses::relational::graph::cfg_types::CallSiteRec;

/// The argument position the get/set bridge reads as the index: `recv.f(index, …)`,
/// with the receiver at position 0. Every site that must agree on it reads it
/// here: a divergence would have `fault_lower` discharge the wrong argument and
/// retarget the access with an unchecked index.
pub(crate) const BRIDGED_INDEX_POSITION: usize = 1;

impl CallSiteRec {
    /// The `0 <= i < ContainerSize(recv)` this call poses, the very obligation of an
    /// `arr[i]` with the container's logical size for the array length: both are
    /// proven by identical means or neither.
    pub(crate) fn bridged_access(&self) -> Option<Obligation> {
        let receiver_size = self.args.first()?.container_size?;
        let index = self.args.get(BRIDGED_INDEX_POSITION)?.own?;
        Some(Obligation {
            index: Index::plain(index),
            bound: Bound::Key(receiver_size),
        })
    }

    /// Whether the bridged index reached its term through `size_ctx`'s width-gated
    /// narrowing peel (`TP >= size width`).
    ///
    /// A discharged bridge then adds `0 <= X < size <= 2^(w-1)-1`, so the truncation
    /// `X as TP` keeps its operand's value: the witness `width_stamp` writes on the
    /// cast. Read where the discharge is decided, the only point both halves exist.
    pub(crate) fn index_passed_a_width_gated_cast(&self) -> bool {
        self.args
            .get(BRIDGED_INDEX_POSITION)
            .is_some_and(|arg| arg.own_via_narrowing_peel)
    }
}
