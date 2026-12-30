//! What the pass tells the decision journal about the releases a type alone
//! does not settle, applied and refused alike, and about every release it does
//! not file.
//!
//! Entry: a verdict and what it is about. Exit: one [`Subject::NameRelease`]
//! line.

use std::fmt::Display;

use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::LeakReason;

use axle_hir::program::HirFunction;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What a [`Subject::NameRelease`] line is about.
#[derive(Clone, Copy)]
pub(in super::super) enum ReleaseSite {
    /// The value a name is declared with.
    Initialiser(HirNodeId),
    /// An allocation or a store of a function.
    Node {
        function: FunctionId,
        node: HirNodeId,
    },
    /// A name of the function, or what it returns, whatever the node.
    Function(FunctionId),
    /// A field a class's teardown leaves: no function or node to name.
    Teardown,
}

impl ReleaseSite {
    fn function(self) -> Option<FunctionId> {
        match self {
            ReleaseSite::Node { function, .. } | ReleaseSite::Function(function) => Some(function),
            ReleaseSite::Initialiser(_) | ReleaseSite::Teardown => None,
        }
    }

    fn node(self) -> Option<HirNodeId> {
        match self {
            ReleaseSite::Initialiser(node) | ReleaseSite::Node { node, .. } => Some(node),
            ReleaseSite::Function(_) | ReleaseSite::Teardown => None,
        }
    }
}

/// File `outcome` for the release at `site`. `detail` is rendered only
/// while a recorder is live.
pub(in super::super) fn note_name_release(
    site: ReleaseSite,
    outcome: Outcome,
    detail: impl Display,
) {
    record(move || Decision {
        pass: "drop_insertion",
        function: site.function(),
        node: site.node(),
        subject: Subject::NameRelease,
        outcome,
        detail: detail.to_string(),
    });
}

/// File `outcome` for the release of what `local` of `f` holds. The line opens
/// with the name, which is what [`Decision::is_about_name`] matches.
pub(in super::super) fn note_local_release(
    f: &HirFunction,
    local: LocalId,
    outcome: Outcome,
    what: impl Display,
) {
    let name = f
        .locals
        .iter()
        .find(|declared| declared.id == local)
        .map_or("", |declared| declared.name.as_str());
    let line = format_args!("`{name}` {what}");
    note_name_release(ReleaseSite::Function(f.id), outcome, line);
}

/// File whether whoever holds the function value at `site` frees its
/// environment.
pub(in super::super) fn note_environment_release(site: ReleaseSite, holder_frees: bool) {
    let (outcome, detail) = match holder_frees {
        true => (
            Outcome::Applied(Reason::NobodyElseHoldsTheEnvironment),
            "the environment has one holder, which frees it",
        ),
        false => (
            Outcome::Declined(Blocker::EnvironmentHeldElsewhere),
            "somebody else may hold the environment",
        ),
    };
    note_name_release(site, outcome, detail);
}

/// The premise a declared leak lacked.
pub(in super::super) fn leak_blocker(reason: LeakReason) -> Blocker {
    match reason {
        LeakReason::ReceiverParked => Blocker::ConstructorParksReceiver,
        LeakReason::ReceiverUnread => Blocker::ConstructorUnread,
        LeakReason::OpenTraitSlot => Blocker::TraitSlotIsOpen,
        LeakReason::EscapeUnproven => Blocker::NoEscapeVerdict,
        LeakReason::NativeOwned => Blocker::NativeOwnsStorage,
        LeakReason::HandleAbandoned => Blocker::HandleNeverClosed,
        LeakReason::DisplacedValueShared => Blocker::DisplacedValueShared,
        LeakReason::DisplacedStoreUnplaced => Blocker::DisplacedStoreUnplaced,
        LeakReason::FieldWrittenOffSpine => Blocker::FieldWrittenOffSpine,
        LeakReason::DisplacedOwnerUnproven => Blocker::DisplacedOwnerUnproven,
        LeakReason::StoredOffTheDeclaringBlock => Blocker::StoredOffDeclaringBlock,
        LeakReason::UnnamedTemporary => Blocker::TemporaryHasNoName,
        LeakReason::HolderWithoutDestructor => Blocker::HolderHasNoDestructor,
        LeakReason::LentToAnUnjoinedTask => Blocker::LentToAnUnjoinedTask,
        LeakReason::PartHeldElsewhere => Blocker::PartHeldElsewhere,
    }
}

impl Walker<'_> {
    /// File that the walk leaves what `local` holds unreleased.
    pub(in super::super) fn note_unreleased(&self, local: LocalId, blocker: Blocker, what: &str) {
        let name = self.local_names.get(&local).map_or("", String::as_str);
        let site = ReleaseSite::Function(self.function);
        let line = format_args!("`{name}` {what}");
        note_name_release(site, Outcome::Declined(blocker), line);
    }
}
