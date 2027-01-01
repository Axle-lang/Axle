//! What each operand of an operation needs to stay readable until the operation is over.
//!
//! An operand is read, then waits: for the operands after it, and for the operation. What
//! frees the storage it names meanwhile would leave it dangling.
//!
//! ```text
//! join(h.part, h.replace(8))
//!      ──┬───  ─────┬──────
//!        │          └─ stores over `h.part`, and frees what it held
//!        └─ read first, still to be used by `join`
//! ```
//!
//! Entry: the operands of one operation, in evaluation order. Exit: the [`Hold`] of each,
//! which [`super::held_handles`] and [`super::held_objects`] turn into names.

use axle_hir::expr::HirExpr;

use crate::hir_passes::memory::caller_reach::Freed;

use super::operand::{Hold, Operand};
use super::{Binder, ProgramFacts};

/// Whether what an operand is read from outlives its use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HolderDuringUse {
    Stays,
    MayBeReleased,
}

impl HolderDuringUse {
    /// While code runs that `may_release` what holds the operand.
    pub(super) fn while_running(may_release: bool) -> Self {
        match may_release {
            true => Self::MayBeReleased,
            false => Self::Stays,
        }
    }

    fn or(self, other: Self) -> Self {
        match self {
            Self::MayBeReleased => Self::MayBeReleased,
            Self::Stays => other,
        }
    }
}

/// What happens to the storage places hold while an operand waits.
#[derive(Clone, Copy)]
struct Wait {
    /// To an object, by a later operand or by the operation.
    objects: HolderDuringUse,
    /// To any storage, an array of numbers and a text included, by a later operand.
    storage: HolderDuringUse,
}

impl Wait {
    /// `self`, with `other` happening as well.
    fn and(self, other: Self) -> Self {
        Self {
            objects: self.objects.or(other.objects),
            storage: self.storage.or(other.storage),
        }
    }
}

impl Binder<'_> {
    /// What running `call` does to the objects its arguments are read from.
    pub(super) fn holders_during(&self, call: &HirExpr) -> HolderDuringUse {
        let ProgramFacts { reach, facts, .. } = self.known;
        HolderDuringUse::while_running(reach.call_releases_a_holder(call, facts))
    }

    /// What each of `operands` needs. `at_use` is what the operation itself does to the
    /// objects they are read from.
    ///
    /// The last operand waits for the operation alone, so they are asked from the last to
    /// the first.
    pub(super) fn holds_of(&self, operands: &[Operand<'_>], at_use: HolderDuringUse) -> Vec<Hold> {
        if !operands.iter().any(|operand| self.is_borrowed(operand)) {
            return vec![Hold::Nothing; operands.len()];
        }

        let mut wait = Wait {
            objects: at_use,
            storage: HolderDuringUse::Stays,
        };
        let mut holds = Vec::with_capacity(operands.len());
        for operand in operands.iter().rev() {
            holds.push(self.hold_of(operand, wait));
            wait = wait.and(self.wait_for(operand.expr));
        }
        holds.reverse();
        holds
    }

    /// Whether `operand` is read from something another owner may release.
    fn is_borrowed(&self, operand: &Operand<'_>) -> bool {
        operand.is_lent_through_a_stored_handle() || self.is_a_look_at_stored_storage(operand)
    }

    /// What `operand` needs to outlive `wait`.
    fn hold_of(&self, operand: &Operand<'_>, wait: Wait) -> Hold {
        let storage_may_go = wait.storage == HolderDuringUse::MayBeReleased;
        if storage_may_go && self.is_a_look_at_stored_storage(operand) {
            return Hold::Itself;
        }

        let object_may_go = wait.objects == HolderDuringUse::MayBeReleased;
        if object_may_go && operand.is_lent_through_a_stored_handle() {
            return Hold::ItsHandle;
        }

        Hold::Nothing
    }

    /// What the operands before `later` go through while it is evaluated.
    fn wait_for(&self, later: &HirExpr) -> Wait {
        let ProgramFacts { reach, facts, .. } = self.known;
        let may_free = |freed| reach.evaluation_may_free(later, freed, facts);
        Wait {
            objects: HolderDuringUse::while_running(may_free(Freed::Object)),
            storage: HolderDuringUse::while_running(may_free(Freed::Storage)),
        }
    }
}
