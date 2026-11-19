//! The facts of the allocation tiers whose releaser is fixed by the tier, and
//! of the stores whose reclaim settles the value they displace.
//!
//! A store's reclaim that releases nothing says why in its own vocabulary — a
//! field store's [`Decline`], what a local store read before its name moved.
//! [`DisplacedLeft`] is the one reading of those refusals as the verdict the
//! decision table files, so a refusal cannot be declared one way by the field
//! reclaim and another by the local one.

use axle_sema_kernel::ownership::decide::{
    ConstructorRaising, Departure, DepartureKind, DepartureReach, Departures, Escape, LeakReason,
    ReclaimingTier,
};

use super::SiteFacts;
use crate::hir_passes::memory::drop_insertion::fields::decline::Decline;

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

/// A store whose own reclaim releases the value it displaces.
pub(in super::super) fn displaced_released_site() -> SiteFacts {
    SiteFacts {
        escape: Escape::Displaced,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::None,
    }
}

/// A store that hands the value it displaces to a holder the proof names
/// elsewhere (a local that still reads it), whose release it then is.
pub(in super::super) fn displaced_handed_on_site() -> SiteFacts {
    SiteFacts {
        escape: Escape::Displaced,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::One(Departure {
            kind: DepartureKind::HandedOn,
            reach: DepartureReach::Always,
        }),
    }
}

/// A store that leaves the value it displaces unreleased, for `reason`.
pub(in super::super) fn displaced_leaked_site(reason: LeakReason) -> SiteFacts {
    SiteFacts {
        escape: Escape::Displaced,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::One(Departure {
            kind: DepartureKind::Leaks { reason },
            reach: DepartureReach::Always,
        }),
    }
}

/// What a local store's reclaim read of the value it displaces, before the name
/// moved.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct DisplacedLocal {
    /// No other release reaches the displaced value.
    pub(in super::super) alone: bool,
    /// The new value cannot be the displaced one.
    pub(in super::super) survives: bool,
}

/// Why a store's reclaim releases nothing of the value it displaces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum DisplacedLeft {
    /// The slot was never written: nothing is displaced, so its release frees
    /// nothing.
    NothingDisplaced,
    /// Another name holds the displaced value's release.
    HeldElsewhere,
    /// The value is left unreleased on purpose, for this reason.
    Leaks(LeakReason),
}

impl DisplacedLeft {
    /// The refusal of a field store's reclaim.
    pub(in super::super) fn of_field(why: Decline) -> Self {
        match why {
            Decline::FirstStore => DisplacedLeft::NothingDisplaced,
            Decline::NotEligible => DisplacedLeft::Leaks(LeakReason::DisplacedValueShared),
            Decline::ImpureReceiver
            | Decline::BlockValue
            | Decline::NotStraightLine
            | Decline::NotSelfReceiver
            | Decline::EarlierWriteUnplaced => {
                DisplacedLeft::Leaks(LeakReason::DisplacedStoreUnplaced)
            }
        }
    }

    /// The refusal of a local store's reclaim: the release another name holds
    /// settles the value, or the store leaves it — unproven when the new value
    /// survives the release, shared when it may be the displaced value itself.
    pub(in super::super) fn of_local(read: DisplacedLocal) -> Self {
        match (read.alone, read.survives) {
            (false, _) => DisplacedLeft::HeldElsewhere,
            (true, true) => DisplacedLeft::Leaks(LeakReason::DisplacedOwnerUnproven),
            (true, false) => DisplacedLeft::Leaks(LeakReason::DisplacedValueShared),
        }
    }

    /// The verdict the decision table files for the store.
    pub(in super::super) fn facts(self) -> SiteFacts {
        match self {
            DisplacedLeft::NothingDisplaced => displaced_released_site(),
            DisplacedLeft::HeldElsewhere => displaced_handed_on_site(),
            DisplacedLeft::Leaks(reason) => displaced_leaked_site(reason),
        }
    }
}
