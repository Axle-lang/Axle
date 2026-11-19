//! The facts of an allocation on the heap, from the producers that prove them.
//!
//! The escape stamp says whether the value leaves its frame. For a value that
//! does, `bindings::moved_out` says where it goes, `bindings::drop_flags`
//! whether it goes on some paths only and `bindings::departing` whether it goes
//! at a statement of its own block. A value that stays states no departure: the
//! frame owns it, whatever else the body does with its name.

use axle_hir::{AllocEscape, HirNodeId, LocalId};
use axle_sema_kernel::ownership::decide::{
    decide, ConstructorRaising, Departure, DepartureKind, DepartureReach, Departures, Escape,
    LeakReason,
};

use super::table::exits_owed_by;
use super::{SiteDecision, SiteFacts};

/// On which paths a value that leaves its frame goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Handover {
    /// On some paths only: a drop flag minted for the binding tells which ran.
    Conditional {
        /// The binding the flag belongs to.
        flag: LocalId,
    },
    /// At a statement of the binding's own block, the frame owning it until then.
    LaterInBlock,
    /// On every path.
    Always,
}

/// What the producers proved about one allocation on the heap.
#[derive(Clone, Debug)]
pub(in super::super) struct HeapSite {
    /// The allocation node.
    pub(in super::super) site: HirNodeId,
    /// The escape verdict stamped on it.
    pub(in super::super) escape: AllocEscape,
    /// On which paths the value leaves, when it does.
    pub(in super::super) handover: Handover,
    /// Where the value goes, when it does.
    pub(in super::super) kind: DepartureKind<HirNodeId>,
}

impl HeapSite {
    /// An allocation read in place, with no binding to guard: a branch arm,
    /// whose value leaves on every path when it leaves at all.
    pub(in super::super) fn arm(site: HirNodeId, escape: AllocEscape) -> Self {
        Self {
            site,
            escape,
            handover: Handover::Always,
            kind: DepartureKind::HandedOn,
        }
    }

    /// The facts the producers state.
    pub(in super::super) fn facts(&self) -> SiteFacts {
        let (escape, departures) = match self.escape {
            AllocEscape::Confined => (Escape::Confined, Departures::None),
            AllocEscape::OutlivesItsSlot => (Escape::OutlivesItsSlot, Departures::None),
            AllocEscape::EscapesToJoinedTasks => (
                Escape::Escapes,
                Departures::One(Departure {
                    kind: DepartureKind::Join { join: self.site },
                    reach: DepartureReach::Always,
                }),
            ),
            AllocEscape::Escapes => (Escape::Escapes, Departures::One(self.departure())),
            AllocEscape::Unproven => (Escape::Escapes, self.unproven_departures()),
        };
        SiteFacts {
            escape,
            constructor: ConstructorRaising::CannotRaise,
            departures,
        }
    }

    /// The decision those facts earn.
    pub(in super::super) fn decision(&self) -> SiteDecision {
        decide(&self.facts())
    }

    /// `true` when the frame releases this site's object on some exit path —
    /// the one rule a branch arm and a binding both read.
    pub(in super::super) fn frame_releases(&self) -> bool {
        exits_owed_by(&self.decision().normal).is_some()
    }

    fn departure(&self) -> Departure<LocalId, HirNodeId> {
        let reach = match self.handover {
            Handover::Conditional { flag } => DepartureReach::Conditional { flag },
            Handover::LaterInBlock => DepartureReach::FromStatement,
            Handover::Always => DepartureReach::Always,
        };
        Departure {
            kind: self.kind.clone(),
            reach,
        }
    }

    /// A site no escape verdict reached has no proof of where it goes, so it is
    /// a declared leak; a refinement the producers did prove still stands.
    fn unproven_departures(&self) -> Departures<LocalId, HirNodeId> {
        match self.handover {
            Handover::Conditional { .. } | Handover::LaterInBlock => {
                Departures::One(self.departure())
            }
            Handover::Always => Departures::One(Departure {
                kind: DepartureKind::Leaks {
                    reason: LeakReason::EscapeUnproven,
                },
                reach: DepartureReach::Always,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_kernel::ownership::decide::ReleaseOwner;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::decision::table::exits_owed_by;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

    const SITE: HirNodeId = HirNodeId::new(7);
    const BINDING: LocalId = LocalId::new(2);

    fn site(escape: AllocEscape, handover: Handover) -> HeapSite {
        HeapSite {
            site: SITE,
            escape,
            handover,
            kind: DepartureKind::OwnParam,
        }
    }

    #[test]
    fn test_heap_site_confined_states_no_departure_and_the_frame_owns_it() {
        let confined = site(AllocEscape::Confined, Handover::Always);
        assert_eq!(confined.facts().departures, Departures::None);
        assert_eq!(confined.decision().normal, ReleaseOwner::Frame);
        let outlives = site(AllocEscape::OutlivesItsSlot, Handover::Always);
        assert_eq!(outlives.decision().normal, ReleaseOwner::Frame);
    }

    #[test]
    fn test_heap_site_a_value_awaited_tasks_share_is_released_after_the_join() {
        let joined = site(AllocEscape::EscapesToJoinedTasks, Handover::Always);
        assert_eq!(
            joined.facts().departures,
            Departures::One(Departure {
                kind: DepartureKind::Join { join: SITE },
                reach: DepartureReach::Always,
            })
        );
        let decision = joined.decision();
        assert_eq!(decision.normal, ReleaseOwner::FrameAfterJoin { join: SITE });
        assert_eq!(
            exits_owed_by(&decision.normal),
            Some(ExitPaths::NormalExitsOnly)
        );
    }

    #[test]
    fn test_heap_site_a_flagged_move_names_the_binding_as_the_flag() {
        let flagged = site(
            AllocEscape::Escapes,
            Handover::Conditional { flag: BINDING },
        );
        assert_eq!(
            flagged.facts().departures,
            Departures::One(Departure {
                kind: DepartureKind::OwnParam,
                reach: DepartureReach::Conditional { flag: BINDING },
            })
        );
        assert_eq!(
            flagged.decision().normal,
            ReleaseOwner::FrameFlagged { flag: BINDING }
        );
    }

    #[test]
    fn test_heap_site_a_departure_at_a_statement_leaves_the_frame_the_owner() {
        let departing = site(AllocEscape::Escapes, Handover::LaterInBlock);
        let decision = departing.decision();
        assert_eq!(decision.normal, ReleaseOwner::Frame);
        assert_eq!(exits_owed_by(&decision.normal), Some(ExitPaths::EveryExit));
    }

    #[test]
    fn test_heap_site_a_launch_departure_names_the_task() {
        let mut launched = site(AllocEscape::Escapes, Handover::Always);
        launched.kind = DepartureKind::Launch;
        assert_eq!(launched.decision().normal, ReleaseOwner::Task);
    }

    #[test]
    fn test_heap_site_an_escape_nobody_names_is_handed_on_not_the_frames() {
        let escaped = HeapSite::arm(SITE, AllocEscape::Escapes);
        let decision = escaped.decision();
        assert_eq!(decision.normal, ReleaseOwner::HandedOn);
        assert_eq!(exits_owed_by(&decision.normal), None);
    }

    #[test]
    fn test_heap_site_without_an_escape_verdict_is_a_declared_leak() {
        let unproven = HeapSite::arm(SITE, AllocEscape::Unproven);
        assert_eq!(
            unproven.decision().normal,
            ReleaseOwner::Leaked {
                reason: LeakReason::EscapeUnproven
            }
        );
    }
}
