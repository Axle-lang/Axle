//! How a launch keeps its arguments alive: the per-argument handover vocabulary
//! the escape pass writes on a `Spawn` and `drop_insertion` and codegen read.

use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::verdict::{CountSource, DepartureKind, HandedRelease, LeakReason};

/// How a launch keeps one of its arguments alive for the task's whole run.
///
/// A task outlives the frame that launched it, so an argument the frame
/// releases at its scope exit is a value the task may still be reading. Each
/// argument is co-owned by the task, handed to it, or left with the frame, and
/// which is a reading of ownership only sema may make (CONV-001).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ArgHandover {
    /// The worker does nothing with it: a scalar, a value the callee takes over
    /// through an `own` parameter, or one this frame does not own.
    #[default]
    Lent,
    /// A strong `Shared<T>` reference the task co-owns: the worker drops it once
    /// the target returns, the class naming the destructor of the last drop.
    CoOwned {
        class: Option<TypeId>,
        count: CountSource,
    },
    /// An owned value the launching frame gives up at the launch; the worker
    /// releases it once the target returns.
    Transferred(HandedRelease),
    /// The argument is a chain of field reads out of an owned object the
    /// launching frame obtained and names nowhere after the launch
    /// ([`crate::expr::HirExpr::field_chain`]). The argument itself stays a borrow,
    /// but the object it points into is handed over whole: the launch packs
    /// the chain's root beside the arguments, and the worker releases it once
    /// the target returns — the object's destructor, which takes the field with
    /// it, then the free. The stamp names the root, so the launch reads it back
    /// without walking the argument.
    RootTransferred {
        /// The local the chain of field reads starts from.
        root: LocalId,
        /// The release the worker owes the root.
        release: HandedRelease,
    },
    /// A stdlib handle the launching frame stops closing: an `i64` box address any
    /// number of tasks may name, with no count to say when the last one is done
    /// and no proof that the frame awaits them all.
    /// Left open rather than closed under a task still using it.
    Abandoned,
}

impl ArgHandover {
    /// Whether the task releases the argument's own slot once its target
    /// returned.
    ///
    /// A [`Self::RootTransferred`] argument answers `false`: it stays a borrow,
    /// and the release is its root's, handed over in a slot of its own.
    pub fn owes_a_release(&self) -> bool {
        match self {
            ArgHandover::CoOwned { .. } | ArgHandover::Transferred(_) => true,
            ArgHandover::Lent | ArgHandover::Abandoned | ArgHandover::RootTransferred { .. } => {
                false
            }
        }
    }

    /// How the argument's own value leaves the launching frame: the task
    /// releases it (`Launch`), or nothing does because the handle is left open
    /// (`Leaks`). `None` when the frame keeps it: lent, co-owned, or a
    /// [`Self::RootTransferred`] borrow, whose root departs on its own local.
    pub fn departure(&self) -> Option<DepartureKind<HirNodeId>> {
        match self {
            ArgHandover::Transferred(_) => Some(DepartureKind::Launch),
            ArgHandover::Abandoned => Some(DepartureKind::Leaks {
                reason: LeakReason::HandleAbandoned,
            }),
            ArgHandover::RootTransferred { .. }
            | ArgHandover::Lent
            | ArgHandover::CoOwned { .. } => None,
        }
    }

    /// `true` when the launching frame no longer releases the argument's own
    /// value: [`Self::departure`] names how it leaves.
    pub fn frame_gives_up(&self) -> bool {
        self.departure().is_some()
    }

    /// `true` when the task only borrows the argument: nothing is raised,
    /// handed over or left open for it, and the launching frame stays the sole
    /// owner of what it passed.
    pub fn is_lent(&self) -> bool {
        match self {
            ArgHandover::Lent => true,
            ArgHandover::CoOwned { .. }
            | ArgHandover::Transferred(_)
            | ArgHandover::RootTransferred { .. }
            | ArgHandover::Abandoned => false,
        }
    }
}

/// The handover an argument has when no analysis wrote one.
pub(super) static LENT: ArgHandover = ArgHandover::Lent;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_arg_handover_a_transferred_argument_departs_by_the_launch() {
        let handed = ArgHandover::Transferred(HandedRelease::String);
        assert_eq!(handed.departure(), Some(DepartureKind::Launch));
        assert!(handed.frame_gives_up());
    }

    #[test]
    fn test_arg_handover_an_abandoned_handle_is_a_declared_leak() {
        assert_eq!(
            ArgHandover::Abandoned.departure(),
            Some(DepartureKind::Leaks {
                reason: LeakReason::HandleAbandoned
            })
        );
    }

    #[test]
    fn test_arg_handover_a_lent_argument_is_no_departure() {
        assert_eq!(ArgHandover::Lent.departure(), None);
        assert!(!ArgHandover::Lent.frame_gives_up());
    }
}
