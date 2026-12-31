//! Whether the release a name owes at its scope's exit serves the value the name
//! is given.
//!
//! Two questions stand between a value and that release, and only the second is
//! answered here:
//!
//! ```text
//!  let a = <value>;
//!     │
//!     ├─ whose is it?            the ownership engine: `Premises::provenance_of`
//!     │                          somebody else's ──► the name releases nothing
//!     │
//!     └─ can the name free it?   [`CalleeReturns::release_by_name`]
//!           an object, a heap array, a call's result     yes
//!           a struct that took every field over          yes, through its destructor
//!           a choice, some branches of which are ours    the branch that ran says
//!           a buffer literal, a frame array              no: another plan serves it
//! ```
//!
//! Entry: the value a declaration or a store carries, and what callees hand over.
//! Exit: a [`ReleaseByName`]. A cast is looked through, since it changes the type
//! and not the storage; a block is not, since what it releases runs before its
//! value is received.
//!
//! Every refusal costs a leak, never a second release.

use axle_hir::expr::{HirExpr, HirExprKind, StorageOrigin};

use axle_sema_facts::ownership::provenance::Premises;

use crate::hir_analyses::alloc_routing::reclaimed_with_frame;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// What the exit release of a name does for the value the name was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(in super::super) enum ReleaseByName {
    /// It frees the value.
    Serves,
    /// It frees the value of some branches of a choice and must leave the others
    /// to their owner: only the branch that ran says which
    /// (`bindings::partly_owned_choice`).
    ServesSomeBranches,
    /// The value is another owner's, or is released by other means.
    ServesNothing,
}

impl CalleeReturns<'_> {
    /// `true` when the release `value`'s name owes at its exit frees it.
    pub(in super::super) fn is_freed_by_its_name(&self, value: &HirExpr) -> bool {
        self.release_by_name(value) == ReleaseByName::Serves
    }

    /// `true` when the binding given `value` becomes its one owner, whatever
    /// means releases it.
    pub(in crate::hir_passes::memory) fn makes_a_sole_owner(&self, value: &HirExpr) -> bool {
        self.provenance_of(value).owes_a_release() || self.is_freed_by_its_name(value)
    }

    /// What the exit release of the name given `value` does for it.
    pub(in super::super) fn release_by_name(&self, value: &HirExpr) -> ReleaseByName {
        let value = value.peel_casts();
        let has_a_plan = match value.storage_origin() {
            StorageOrigin::Branch => return self.release_of_a_choice(value),
            StorageOrigin::Object(_)
            | StorageOrigin::ThreadHandle
            | StorageOrigin::Call(_)
            | StorageOrigin::StructLiteral(_) => true,
            // The frame gives a stack or an arena array back itself: the release
            // would hand the allocator a frame address.
            StorageOrigin::ZeroedBuffer => !reclaimed_with_frame(value),
            StorageOrigin::EnumLiteral(payload) => payload
                .iter()
                .any(|part| part.ty.enum_payload_is_taken_over()),
            // The tier of these is routed per site once this pass has run, and one
            // plan filed ahead cannot be right for every tier.
            StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat => false,
            // Released through a count, an environment, or the frame.
            StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::WeakShare
            | StorageOrigin::Unshared
            | StorageOrigin::Environment
            | StorageOrigin::FrameObject => false,
            StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Cast
            | StorageOrigin::Awaited
            | StorageOrigin::Launch
            | StorageOrigin::LocalRead(_)
            | StorageOrigin::ParamRead(_)
            | StorageOrigin::Projection
            | StorageOrigin::OtherRead
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::NoStorage => false,
        };
        match has_a_plan && self.provenance_of(value).owes_a_release() {
            true => ReleaseByName::Serves,
            false => ReleaseByName::ServesNothing,
        }
    }

    /// The answer of a choice, over the branches that give the name a value.
    fn release_of_a_choice(&self, choice: &HirExpr) -> ReleaseByName {
        let mut some_served = false;
        let mut some_not = false;
        for branch in choice.value_leaves_through_casts() {
            let gives_nothing =
                branch.leaves_join() || matches!(branch.kind, HirExprKind::NullLiteral);
            if gives_nothing {
                continue;
            }
            match self.is_freed_by_its_name(branch) {
                true => some_served = true,
                false => some_not = true,
            }
        }
        match (some_served, some_not) {
            (true, false) => ReleaseByName::Serves,
            (true, true) => ReleaseByName::ServesSomeBranches,
            (false, _) => ReleaseByName::ServesNothing,
        }
    }
}

#[cfg(test)]
#[path = "release_by_name_tests.rs"]
mod tests;
