//! What the router tells the decision journal about one allocation.
//!
//! Entry: an allocation node and the tier the pure classifiers in
//! [`super::strategy`] chose for it. Exit: the lines [`Subject::AllocationTier`]
//! holds for that node, filed once, by the router alone.
//!
//! The classifiers stay silent on purpose: the scope-exit release asks the same
//! functions before this pass runs, and a recording classifier would file the
//! same allocation once per question.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{ArrayCountCheck, HirAllocStrategy};

use axle_hir::expr::{FramePlacement, FrameRefusal, HirExpr, HirNewArray};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::huge_tier;

use super::strategy::ArrayHolder;

/// The pass that files these lines.
const PASS: &str = "alloc_routing";

/// Why a `new T[n]` landed in the tier it did, and why it is not in its frame.
pub(super) struct NewArrayAccount {
    /// The verdict on the tier itself.
    tier: Outcome,
    /// The premise the frame placements lacked, when the buffer sits outside
    /// the frame although a frame could be asked.
    frame_refusal: Option<Blocker>,
}

impl NewArrayAccount {
    /// Read the account off the node's own stamps and the tier it was given.
    pub(super) fn of(m: &HirNewArray, holder: ArrayHolder, strategy: HirAllocStrategy) -> Self {
        let tier = match (holder, strategy) {
            (ArrayHolder::Shared, _) => Outcome::Applied(Reason::SharedHandleHoldsTheArray),
            (ArrayHolder::Owned, HirAllocStrategy::StackAlloca | HirAllocStrategy::ArenaBump) => {
                Outcome::Applied(Reason::FrameConfinedBuffer)
            }
            (ArrayHolder::Owned, HirAllocStrategy::HugeUnzeroed | HirAllocStrategy::HugeZeroed) => {
                Outcome::Applied(Reason::HugeTierExactSize)
            }
            (
                ArrayHolder::Owned,
                HirAllocStrategy::LibcUnzeroed
                | HirAllocStrategy::LibcZeroed
                | HirAllocStrategy::SharedAlloc
                | HirAllocStrategy::StdlibFfiHandle,
            ) => match has_static_total(m) {
                true => Outcome::Applied(Reason::DeclaringInitConstCount),
                false => Outcome::Declined(Blocker::SizeNotStatic),
            },
        };
        let frame_refusal = match holder {
            ArrayHolder::Shared => None,
            ArrayHolder::Owned => frame_refusal_of(m),
        };
        Self {
            tier,
            frame_refusal,
        }
    }

    /// File the tier line, then the frame refusal when there is one.
    pub(super) fn record(
        self,
        m: &HirNewArray,
        strategy: HirAllocStrategy,
        check: ArrayCountCheck,
    ) {
        let node = m.count.id;
        let tier = self.tier;
        record(move || Decision {
            pass: PASS,
            function: None,
            node: Some(node),
            subject: Subject::AllocationTier,
            outcome: tier,
            detail: format!("{strategy:?}, {check:?}"),
        });
        if let Some(blocker) = self.frame_refusal {
            record(move || Decision {
                pass: PASS,
                function: None,
                node: Some(node),
                subject: Subject::AllocationTier,
                outcome: Outcome::Declined(blocker),
                detail: format!("not placed in its frame; stays on {strategy:?}"),
            });
        }
    }
}

/// Whether the buffer's total byte size is a compile-time constant. A known
/// total below the huge-tier threshold is the threshold answering, not a
/// missing premise.
fn has_static_total(m: &HirNewArray) -> bool {
    huge_tier::constant_count(&m.count).is_some() && m.elem.storage_size_bytes().is_some()
}

/// The premise the frame lacked, or `None` when the buffer lives in it.
///
/// A shape both frame placements admit and the escape stamp did not confine is
/// the one case left once the shape's own refusals are told apart.
fn frame_refusal_of(m: &HirNewArray) -> Option<Blocker> {
    if m.lives_in_frame() || m.lives_in_arena() {
        return None;
    }
    match m.frame_placement() {
        FramePlacement::Slot | FramePlacement::Arena => Some(Blocker::EscapesFrame),
        FramePlacement::Refused(FrameRefusal::ElementsOwnResources) => {
            Some(Blocker::ElementsOwnResources)
        }
        FramePlacement::Refused(FrameRefusal::GrownByRealloc) => {
            Some(Blocker::BufferGrownByRealloc)
        }
    }
}

/// File the tier of a `T[N](v)` repeat: the repeat has no frame rung of its
/// own, so one line says which heap tier its size routed to, or why it could
/// not be routed by size.
pub(super) fn record_array_repeat(
    node: HirNodeId,
    value: &HirExpr,
    count: &HirExpr,
    headered: bool,
    strategy: HirAllocStrategy,
) {
    let static_total =
        huge_tier::constant_count(count).is_some() && value.ty.storage_size_bytes().is_some();
    let outcome = match (headered, static_total, strategy) {
        (true, _, _) => Outcome::Declined(Blocker::BufferStoredInDynamicSlot),
        (false, false, _) => Outcome::Declined(Blocker::SizeNotStatic),
        (false, true, HirAllocStrategy::HugeUnzeroed | HirAllocStrategy::HugeZeroed) => {
            Outcome::Applied(Reason::HugeTierExactSize)
        }
        (
            false,
            true,
            HirAllocStrategy::StackAlloca
            | HirAllocStrategy::LibcUnzeroed
            | HirAllocStrategy::LibcZeroed
            | HirAllocStrategy::ArenaBump
            | HirAllocStrategy::SharedAlloc
            | HirAllocStrategy::StdlibFfiHandle,
        ) => Outcome::Applied(Reason::DeclaringInitConstCount),
    };
    record(move || Decision {
        pass: PASS,
        function: None,
        node: Some(node),
        subject: Subject::AllocationTier,
        outcome,
        detail: format!("{strategy:?}"),
    });
}
