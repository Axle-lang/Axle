//! The premise a block lacks to be a grow `realloc` can take over, and the
//! decision journal's record of it.
//!
//! Entry: a block that allocates an array and releases one, and the furthest
//! premise the recognisers reached before giving up. Exit: one journal line
//! under the allocation's node. A block that does not do both was never a
//! candidate and files nothing: a lone `free_array` is the common case, and a
//! refusal for each would bury the ones someone asked for.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::CopyBounds;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// The pass name every journal line of this module is filed under.
pub(super) const PASS_NAME: &str = "realloc_idiom";

/// The premise a considered block lacks.
///
/// Declared in the order the grow shape is met, and ordered by it: the later
/// miss of the two spellings is the premise a block reached further, so the one a
/// reader can repair next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Miss {
    /// Neither spelling of the grow anchors in the block.
    NoRecognisedGrowShape,
    /// A release in the block tears down each element.
    ReleaseCarriesElementCleanup,
    /// No statement is the copy of a leading prefix.
    CopyNotALeadingPrefix,
    /// The copy loop's counter is not proven to start at zero.
    CopyCounterNotProvenZero,
    /// The replacement's allocation is not reached from the copy.
    ReplacementAllocationNotAdjacent,
    /// The allocation is in a tier, or holds elements, `realloc` cannot take.
    AllocationTierCannotRealloc,
    /// A checked copy's count cannot be read at the allocation.
    CheckedCountMovesBeforeTheAllocation,
    /// The old buffer is named outside the grow.
    OldBufferStillNamed,
}

impl Miss {
    /// File the refusal under the allocation `node`.
    pub(crate) fn file(self, node: HirNodeId) {
        record(move || {
            let (blocker, detail) = self.blocker();
            Decision {
                pass: PASS_NAME,
                function: None,
                node: Some(node),
                subject: Subject::ReallocFusion,
                outcome: Outcome::Declined(blocker),
                detail: detail.to_string(),
            }
        });
    }

    fn blocker(self) -> (Blocker, &'static str) {
        match self {
            Miss::NoRecognisedGrowShape => (
                Blocker::NoRecognisedGrowShape,
                "the block allocates an array and releases one, but neither as `let old = place; place = new ..; copy; free(old)` nor as `let new = new ..; copy; free(place); place = new`",
            ),
            Miss::ReleaseCarriesElementCleanup => (
                Blocker::ReleaseCarriesElementCleanup,
                "the release tears down each element, and `realloc` moves elements instead of destroying them",
            ),
            Miss::CopyNotALeadingPrefix => (
                Blocker::CopyNotALeadingPrefix,
                "no statement copies the old buffer into the new one as a leading prefix: a bulk copy of `0..n`, or a unit-step `new[i] = old[i]` loop over `0..n`",
            ),
            Miss::CopyCounterNotProvenZero => (
                Blocker::CopyCounterNotProvenZero,
                "the copy loop's counter is not set to the literal 0 by the last statement that names it before the loop",
            ),
            Miss::ReplacementAllocationNotAdjacent => (
                Blocker::ReplacementAllocationNotAdjacent,
                "the replacement's allocation is not reached from the copy through plain bindings that cannot read the old buffer, call, or leave the block",
            ),
            Miss::AllocationTierCannotRealloc => (
                Blocker::AllocationTierCannotRealloc,
                "the allocation is not a heap malloc or calloc of elements `realloc` can move: another tier, a zero-fill over owning elements, or already superseding a buffer",
            ),
            Miss::CheckedCountMovesBeforeTheAllocation => (
                Blocker::CheckedCountMovesBeforeTheAllocation,
                "the copy keeps its bounds guard, and its count is not a literal or a signed place that nothing between the allocation and the copy writes",
            ),
            Miss::OldBufferStillNamed => (
                Blocker::OldBufferStillNamed,
                "another statement of the block, or its tail, names the old buffer or its snapshot",
            ),
        }
    }
}

/// File that the allocation `node` was stamped as the grow of the buffer its
/// copy and release are deleted for.
pub(crate) fn file_applied(node: HirNodeId, bounds: CopyBounds) {
    record(move || {
        let guard = match bounds {
            CopyBounds::Proven => "the copy's accesses were proven in bounds, so no guard remains",
            CopyBounds::Checked => "the copy's accesses were guarded, so one comparison stands in front of the `realloc`",
        };
        Decision {
            pass: PASS_NAME,
            function: None,
            node: Some(node),
            subject: Subject::ReallocFusion,
            outcome: Outcome::Applied(Reason::GrowCopyFoldedIntoRealloc),
            detail: format!(
                "the copy of the live prefix and the release of the old block are deleted, and the allocation grows the old block in place; {guard}"
            ),
        }
    });
}
