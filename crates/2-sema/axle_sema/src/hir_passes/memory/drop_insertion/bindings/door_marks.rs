//! The walk's half of the agreement on doors: every door the planner counted
//! for a flagged name is one the walk reaches and marks.
//!
//! A drop flag is set at each door its name leaves by, ahead of the statement
//! for a door on its spine, at the operand for any other
//! (`bindings::flag_in_place`). A door the planner counted and the walk never
//! reached leaves the flag clear while the value leaves, and the exit releases
//! what the new holder releases too. The walk counts the doors it reaches, and
//! a body where the two counts differ is refused with an internal error rather
//! than emitted.
//!
//! Entry: the planned sets and the door counts of the untouched body
//! (`bindings::door_tally`). Exit: after the walk, the flagged names whose
//! counts differ, each reported once.

use std::collections::{HashMap, HashSet};

use axle_hir::LocalId;

use super::owner_set::OwnerSet;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The doors of the flagged names: how many were planned, how many the walk
/// reached.
#[derive(Debug, Default)]
pub(in super::super) struct DoorMarks {
    /// How many doors each member of a planned set leaves by.
    planned: HashMap<LocalId, usize>,
    /// How many of those the walk has reached.
    reached: HashMap<LocalId, usize>,
    /// The members whose declaration gave them a flag: only those are held to
    /// their count, since a member withheld at its declaration has no flag to
    /// set and its doors are answered by the withholding.
    enrolled: HashSet<LocalId>,
}

/// A flagged name the walk did not reach every planned door of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct DoorShortfall {
    /// The name.
    pub(in super::super) local: LocalId,
    /// The doors the planner counted.
    pub(in super::super) planned: usize,
    /// The doors the walk reached.
    pub(in super::super) reached: usize,
}

impl DoorMarks {
    /// The doors of every member of `sets`, read off `counts`.
    pub(in super::super) fn planned(sets: &[OwnerSet], counts: &HashMap<LocalId, usize>) -> Self {
        let planned = sets
            .iter()
            .flat_map(OwnerSet::members)
            .map(|member| (member, counts.get(&member).copied().unwrap_or(0)))
            .collect();
        Self {
            planned,
            reached: HashMap::new(),
            enrolled: HashSet::new(),
        }
    }

    /// Record that the walk reached a door `local` leaves by.
    pub(in super::super) fn note_reached(&mut self, local: LocalId) {
        if self.planned.contains_key(&local) {
            *self.reached.entry(local).or_default() += 1;
        }
    }

    /// Record that the declaration of `local` gave it a flag.
    pub(in super::super) fn enrol(&mut self, local: LocalId) {
        self.enrolled.insert(local);
    }

    /// Each enrolled name whose planned doors the walk did not all reach, in
    /// id order.
    pub(in super::super) fn shortfalls(&self) -> Vec<DoorShortfall> {
        let mut shortfalls: Vec<DoorShortfall> = self
            .enrolled
            .iter()
            .filter_map(|local| {
                let planned = self.planned.get(local).copied().unwrap_or(0);
                let reached = self.reached.get(local).copied().unwrap_or(0);
                (planned != reached).then_some(DoorShortfall {
                    local: *local,
                    planned,
                    reached,
                })
            })
            .collect();
        shortfalls.sort_by_key(|shortfall| shortfall.local.0);
        shortfalls
    }
}

impl Walker<'_> {
    /// Refuse the body when the walk did not reach every planned door of a
    /// flagged name: one door unmarked is a value its new holder and the exit
    /// both release.
    pub(in super::super) fn check_door_marks(&mut self) {
        for shortfall in self.drop_flags.door_marks().shortfalls() {
            self.errors.push(SemanticError::drop_flag_door_unreached(
                shortfall.local.0,
                shortfall.planned,
                shortfall.reached,
                self.fn_span,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: LocalId = LocalId::new(1);
    const ALIAS: LocalId = LocalId::new(2);
    const STRANGER: LocalId = LocalId::new(9);

    fn marks() -> DoorMarks {
        let set = OwnerSet {
            owner: OWNER,
            aliases: vec![ALIAS],
            joined: Vec::new(),
            adopted_by: None,
            parted: Vec::new(),
        };
        let counts = HashMap::from([(OWNER, 2), (ALIAS, 1)]);
        DoorMarks::planned(&[set], &counts)
    }

    #[test]
    fn test_door_marks_every_door_reached_leaves_no_shortfall() {
        let mut marks = marks();
        marks.enrol(OWNER);
        marks.note_reached(OWNER);
        marks.note_reached(OWNER);
        marks.note_reached(STRANGER);
        assert!(marks.shortfalls().is_empty());
    }

    #[test]
    fn test_door_marks_a_door_never_reached_is_a_shortfall() {
        let mut marks = marks();
        marks.enrol(OWNER);
        marks.enrol(ALIAS);
        marks.note_reached(OWNER);
        marks.note_reached(OWNER);
        assert_eq!(
            marks.shortfalls(),
            vec![DoorShortfall {
                local: ALIAS,
                planned: 1,
                reached: 0,
            }]
        );
    }

    #[test]
    fn test_door_marks_a_name_without_a_flag_is_not_held_to_its_count() {
        let marks = marks();
        assert!(marks.shortfalls().is_empty());
    }
}
