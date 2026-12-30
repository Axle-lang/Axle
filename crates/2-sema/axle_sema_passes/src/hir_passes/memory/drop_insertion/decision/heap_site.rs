//! The facts of an allocation on the heap, from the producers that prove them.
//!
//! The escape stamp says whether the value leaves its frame. For a value that
//! does, `bindings::departure_kinds` says where it goes, `bindings::drop_flags`
//! whether it goes on some paths only and `bindings::departing` whether it goes
//! at a statement of its own block. A value that stays states no departure: the
//! frame owns it, whatever else the body does with its name.
//!
//! A value that leaves with no recorded departure states none either, and the
//! kernel refuses it: "nobody says where it goes" is never read as "someone
//! else releases it". The two producers that prove a departure happens without
//! naming its door — a flag minted for some paths, a statement the value leaves
//! through — state it handed on, and so do several recorded doors, which no
//! single kind names.

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::{AllocEscape, DepartureKind, LeakReason};

use axle_sema_ownership::decide::{
    decide, ConstructorRaising, Departure, DepartureReach, Departures, Escape,
};

use super::table::exits_owed_by;
use super::{SiteDecision, SiteFacts};
use crate::hir_passes::memory::drop_insertion::bindings::departure_kinds::RecordedDepartures;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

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
    /// What the producers recorded of where the value goes.
    pub(in super::super) departures: RecordedDepartures,
}

impl HeapSite {
    /// An allocation read in place, with no binding to guard — an argument, a
    /// returned or stored value, a branch arm — whose value leaves on every
    /// path when it leaves at all, by what its position recorded.
    pub(in super::super) fn in_place(
        site: HirNodeId,
        escape: AllocEscape,
        departures: RecordedDepartures,
    ) -> Self {
        Self {
            site,
            escape,
            handover: Handover::Always,
            departures,
        }
    }

    /// The facts the producers state.
    pub(in super::super) fn facts(&self) -> SiteFacts {
        let (escape, departures) = match self.escape {
            AllocEscape::Confined | AllocEscape::SharesAHeapSlot => {
                (Escape::Confined, Departures::None)
            }
            AllocEscape::OutlivesItsSlot => (Escape::OutlivesItsSlot, Departures::None),
            AllocEscape::EscapesToJoinedTasks => (
                Escape::Escapes,
                Departures::One(Departure {
                    kind: DepartureKind::Join { join: self.site },
                    reach: DepartureReach::Always,
                }),
            ),
            AllocEscape::Escapes => (Escape::Escapes, self.escaping_departures()),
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

    /// The exits the frame releases this site's object on, `None` when it
    /// releases it on none — the one rule a branch arm and a binding both read.
    pub(in super::super) fn exits_owed(&self) -> Option<ExitPaths> {
        exits_owed_by(&self.decision().normal)
    }

    /// The departure the producers proved, or none: the kernel answers an
    /// escaping value that departs nowhere with its refusal.
    fn escaping_departures(&self) -> Departures<LocalId, HirNodeId> {
        match self.departure() {
            Some(departure) => Departures::One(departure),
            None => Departures::None,
        }
    }

    /// A site no escape verdict reached has no proof of where it goes, so it is
    /// a declared leak; a refinement the producers did prove still stands.
    fn unproven_departures(&self) -> Departures<LocalId, HirNodeId> {
        let declared_leak = Departure {
            kind: DepartureKind::Leaks {
                reason: LeakReason::EscapeUnproven,
            },
            reach: DepartureReach::Always,
        };
        match self.handover {
            Handover::Conditional { .. } | Handover::LaterInBlock => {
                Departures::One(self.departure().unwrap_or(declared_leak))
            }
            Handover::Always => Departures::One(declared_leak),
        }
    }

    fn departure(&self) -> Option<Departure<LocalId, HirNodeId>> {
        let reach = match self.handover {
            Handover::Conditional { flag } => DepartureReach::Conditional { flag },
            Handover::LaterInBlock => DepartureReach::FromStatement,
            Handover::Always => DepartureReach::Always,
        };
        Some(Departure {
            kind: self.stated_kind()?,
            reach,
        })
    }

    /// The door the value leaves by, as far as a producer proved one.
    ///
    /// A value lent to a task is a declared leak only when nothing says where it
    /// goes: one that leaves at a statement is the frame's on the exits before it.
    fn stated_kind(&self) -> Option<DepartureKind<HirNodeId>> {
        match (&self.departures, self.handover) {
            (RecordedDepartures::One(kind), _) => Some(kind.clone()),
            (RecordedDepartures::Several, _)
            | (
                RecordedDepartures::Unrecorded
                | RecordedDepartures::LentToATask
                | RecordedDepartures::OnlyAPart,
                Handover::Conditional { .. } | Handover::LaterInBlock,
            ) => Some(DepartureKind::HandedOn),
            (RecordedDepartures::LentToATask, Handover::Always) => Some(DepartureKind::Leaks {
                reason: LeakReason::LentToAnUnjoinedTask,
            }),
            (RecordedDepartures::OnlyAPart, Handover::Always) => Some(DepartureKind::Leaks {
                reason: LeakReason::PartHeldElsewhere,
            }),
            (RecordedDepartures::Unrecorded, Handover::Always) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_ownership::decide::{Refusal, ReleaseOwner};

    use super::*;

    const SITE: HirNodeId = HirNodeId::new(7);
    const BINDING: LocalId = LocalId::new(2);

    fn site(escape: AllocEscape, handover: Handover) -> HeapSite {
        HeapSite {
            site: SITE,
            escape,
            handover,
            departures: RecordedDepartures::One(DepartureKind::OwnParam),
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
        launched.departures = RecordedDepartures::One(DepartureKind::Launch);
        assert_eq!(launched.decision().normal, ReleaseOwner::Task);
    }

    /// An escape nobody records a door for is the kernel's refusal, never a
    /// hand-over to a holder nobody named.
    #[test]
    fn test_heap_site_an_escape_with_no_recorded_departure_is_refused() {
        let escaped =
            HeapSite::in_place(SITE, AllocEscape::Escapes, RecordedDepartures::Unrecorded);
        assert_eq!(escaped.facts().departures, Departures::None);
        assert_eq!(
            escaped.decision().normal,
            ReleaseOwner::Unproven {
                reason: Refusal::NoRuleClaimed
            }
        );
    }

    #[test]
    fn test_heap_site_several_recorded_doors_hand_the_value_on() {
        let mut several = site(AllocEscape::Escapes, Handover::Always);
        several.departures = RecordedDepartures::Several;
        let decision = several.decision();
        assert_eq!(decision.normal, ReleaseOwner::HandedOn);
        assert_eq!(exits_owed_by(&decision.normal), None);
    }

    /// The statement a departing binding leaves through proves a departure
    /// without naming its door: the frame owns the value until it.
    #[test]
    fn test_heap_site_a_departure_at_a_statement_with_no_recorded_door_is_the_frames_until_it() {
        let mut departing = site(AllocEscape::Escapes, Handover::LaterInBlock);
        departing.departures = RecordedDepartures::Unrecorded;
        assert_eq!(departing.decision().normal, ReleaseOwner::Frame);
    }

    /// A task borrows the value and no proof found the frame waiting for it.
    #[test]
    fn test_heap_site_lent_to_a_task_on_every_path_is_a_declared_leak() {
        let lent = HeapSite::in_place(SITE, AllocEscape::Escapes, RecordedDepartures::LentToATask);
        assert_eq!(
            lent.decision().normal,
            ReleaseOwner::Leaked {
                reason: LeakReason::LentToAnUnjoinedTask,
            }
        );
    }

    /// Whoever holds the part reads it after the frame: freeing the value would free it.
    #[test]
    fn test_heap_site_a_part_of_which_leaves_is_a_declared_leak() {
        let parted = HeapSite::in_place(SITE, AllocEscape::Escapes, RecordedDepartures::OnlyAPart);
        assert_eq!(
            parted.decision().normal,
            ReleaseOwner::Leaked {
                reason: LeakReason::PartHeldElsewhere,
            }
        );
    }

    /// `if (bad) { return 1; } spawn read(s);`: the task has nothing yet when the
    /// first exit runs, which releases `s`.
    #[test]
    fn test_heap_site_lent_to_a_task_at_a_statement_is_the_frames_until_it() {
        let mut lent = site(AllocEscape::Escapes, Handover::LaterInBlock);
        lent.departures = RecordedDepartures::LentToATask;
        assert_eq!(lent.decision().normal, ReleaseOwner::Frame);
    }

    #[test]
    fn test_heap_site_without_an_escape_verdict_is_a_declared_leak() {
        let declared = ReleaseOwner::Leaked {
            reason: LeakReason::EscapeUnproven,
        };
        let unproven =
            HeapSite::in_place(SITE, AllocEscape::Unproven, RecordedDepartures::Unrecorded);
        assert_eq!(unproven.decision().normal, declared);
        let mut flagged = site(
            AllocEscape::Unproven,
            Handover::Conditional { flag: BINDING },
        );
        flagged.departures = RecordedDepartures::Unrecorded;
        assert_eq!(
            flagged.decision().normal,
            ReleaseOwner::FrameFlagged { flag: BINDING }
        );
    }
}
