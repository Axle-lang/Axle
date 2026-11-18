//! The facts of the allocation tiers whose releaser is fixed by the tier.

use axle_sema_kernel::ownership::decide::{
    ConstructorRaising, Departure, DepartureKind, DepartureReach, Departures, Escape,
    ReclaimingTier,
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

/// An allocation in a tier that reclaims it whole: no release is filed for the
/// value, whoever holds it.
pub(in super::super) fn tier_site(tier: ReclaimingTier) -> SiteFacts {
    SiteFacts {
        escape: Escape::HeldByTier { tier },
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::None,
    }
}

/// A buffer read in place that leaves its frame: whatever receives it owns its
/// release, and nothing here names which.
pub(in super::super) fn handed_on_site() -> SiteFacts {
    SiteFacts {
        escape: Escape::Escapes,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::One(Departure {
            kind: DepartureKind::HandedOn,
            reach: DepartureReach::Always,
        }),
    }
}
