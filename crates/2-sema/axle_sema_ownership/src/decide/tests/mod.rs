//! Tests of the decision layer: the fixpoint, the rule table, the table's
//! floor and the two-way field check.

use axle_hir_core::verdict::{DepartureKind, KeptAt, LeakReason, Retention, UnwindOwner};

use super::*;

mod claims;
mod field_table;
mod retention;
mod rules;
mod rules_twisted;
mod table;

type Facts = SiteFacts<&'static str, &'static str, u32>;
type Owner = ReleaseOwner<&'static str, &'static str>;
type Dep = Departure<&'static str, &'static str>;

const FLAG: &str = "moved_in_branch";
const JOIN: &str = "worker_join";

const ALL_KEPT_AT: [KeptAt; 7] = [
    KeptAt::Field,
    KeptAt::Closure,
    KeptAt::Launch,
    KeptAt::Returned,
    KeptAt::Thrown,
    KeptAt::Callee,
    KeptAt::Unmodelled,
];

const ALL_LEAKS: [LeakReason; 15] = [
    LeakReason::ReceiverParked,
    LeakReason::ReceiverUnread,
    LeakReason::OpenTraitSlot,
    LeakReason::EscapeUnproven,
    LeakReason::NativeOwned,
    LeakReason::HandleAbandoned,
    LeakReason::DisplacedValueShared,
    LeakReason::DisplacedStoreUnplaced,
    LeakReason::FieldWrittenOffSpine,
    LeakReason::DisplacedOwnerUnproven,
    LeakReason::StoredOffTheDeclaringBlock,
    LeakReason::UnnamedTemporary,
    LeakReason::HolderWithoutDestructor,
    LeakReason::LentToAnUnjoinedTask,
    LeakReason::PartHeldElsewhere,
];

/// Breaks the build when `LeakReason` gains a variant [`ALL_LEAKS`] does not
/// list: the combination tests would otherwise never enter it.
#[allow(dead_code)]
fn all_leaks_is_exhaustive(reason: LeakReason) {
    match reason {
        LeakReason::ReceiverParked
        | LeakReason::ReceiverUnread
        | LeakReason::OpenTraitSlot
        | LeakReason::EscapeUnproven
        | LeakReason::NativeOwned
        | LeakReason::HandleAbandoned
        | LeakReason::DisplacedValueShared
        | LeakReason::DisplacedStoreUnplaced
        | LeakReason::FieldWrittenOffSpine
        | LeakReason::DisplacedOwnerUnproven
        | LeakReason::StoredOffTheDeclaringBlock
        | LeakReason::UnnamedTemporary
        | LeakReason::HolderWithoutDestructor
        | LeakReason::LentToAnUnjoinedTask
        | LeakReason::PartHeldElsewhere => {}
    }
}
