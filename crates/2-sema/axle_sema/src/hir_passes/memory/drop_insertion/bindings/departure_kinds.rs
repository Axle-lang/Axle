//! Where each local of a body goes when it leaves the frame, in the ownership
//! kernel's departure kinds.
//!
//! Entry: the departures `bindings::moved_out` meets while it walks the untouched
//! body. Exit: per local, the distinct ways it leaves, which an allocation site
//! states as its departures.

use std::collections::HashMap;

use axle_hir::{ArgHandover, HirLValue, HirNodeId, LocalId};
use axle_sema_kernel::ownership::decide::{DepartureKind, LeakReason};

/// The ways each local of a body leaves the frame, without repeats.
#[derive(Debug, Default)]
pub(in super::super) struct DepartureKinds {
    by_local: HashMap<LocalId, Vec<DepartureKind<HirNodeId>>>,
}

impl DepartureKinds {
    pub(super) fn note(&mut self, local: LocalId, kind: DepartureKind<HirNodeId>) {
        let kinds = self.by_local.entry(local).or_default();
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }

    /// The one way `local` leaves, when the body gives it exactly one; `None`
    /// for a local that leaves by no recorded way or by several, which a caller
    /// states as a hand-over it does not name.
    pub(in super::super) fn sole(&self, local: LocalId) -> Option<DepartureKind<HirNodeId>> {
        match self.by_local.get(&local)?.as_slice() {
            [only] => Some(only.clone()),
            [] | [_, _, ..] => None,
        }
    }
}

/// The departure a launch's handover of an argument the frame gives up is: the
/// task releases it, or nothing does because the handle is left open.
pub(super) fn handed_over_kind(handover: &ArgHandover) -> DepartureKind<HirNodeId> {
    match handover {
        ArgHandover::Abandoned => DepartureKind::Leaks {
            reason: LeakReason::HandleAbandoned,
        },
        ArgHandover::Transferred(_)
        | ArgHandover::RootTransferred { .. }
        | ArgHandover::Lent
        | ArgHandover::CoOwned { .. } => DepartureKind::Launch,
    }
}

/// The departure a store into `target` is: an array slot is a container, every
/// other place an outliving value is written through is a field.
pub(super) fn stored_into_kind(target: &HirLValue) -> DepartureKind<HirNodeId> {
    match target {
        HirLValue::Index { .. } => DepartureKind::Container,
        HirLValue::Field { .. }
        | HirLValue::Deref(_)
        | HirLValue::Local(_)
        | HirLValue::Param(_)
        | HirLValue::Error => DepartureKind::Field,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: LocalId = LocalId::new(3);

    #[test]
    fn test_departure_kinds_one_way_is_sole() {
        let mut kinds = DepartureKinds::default();
        kinds.note(LOCAL, DepartureKind::OwnParam);
        kinds.note(LOCAL, DepartureKind::OwnParam);
        assert_eq!(kinds.sole(LOCAL), Some(DepartureKind::OwnParam));
    }

    #[test]
    fn test_departure_kinds_two_ways_name_no_sole_one() {
        let mut kinds = DepartureKinds::default();
        kinds.note(LOCAL, DepartureKind::OwnParam);
        kinds.note(LOCAL, DepartureKind::Field);
        assert_eq!(kinds.sole(LOCAL), None);
    }

    #[test]
    fn test_departure_kinds_an_abandoned_handle_is_a_declared_leak() {
        let kind = handed_over_kind(&ArgHandover::Abandoned);
        assert_eq!(
            kind,
            DepartureKind::Leaks {
                reason: LeakReason::HandleAbandoned
            }
        );
    }
}
