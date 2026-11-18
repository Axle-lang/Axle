//! The facts of the allocation tiers whose releaser is fixed by the tier.

use axle_sema_kernel::ownership::decide::{
    ConstructorRaising, Departure, DepartureKind, DepartureReach, Departures, Escape,
};

use super::SiteFacts;

/// A value the frame owns and reclaims — a stack object, or the object a branch
/// picks among confined ones — running its destructor at the scope exit when
/// the class has one.
pub(in super::super) fn frame_site() -> SiteFacts {
    SiteFacts {
        escape: Escape::Confined,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::None,
    }
}

/// A counted object: the value outlives the frame by its count, and the last
/// drop releases it.
pub(in super::super) fn counted_site() -> SiteFacts {
    SiteFacts {
        escape: Escape::Escapes,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::One(Departure {
            kind: DepartureKind::Counted,
            reach: DepartureReach::Always,
        }),
    }
}
