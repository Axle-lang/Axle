//! The walk's half of the agreement on doors: every door the planner counted
//! for a flagged name is one the walk reaches and marks, door by door.
//!
//! A drop flag is set at each door its name leaves by, ahead of the statement
//! for a door on its spine, at the operand for any other
//! (`bindings::flag_in_place`). A door the planner counted and the walk never
//! reached leaves the flag clear while the value leaves, and the exit releases
//! what the new holder releases too. The two sides are compared per door (the
//! name and the operand slot it leaves through), so a door marked twice cannot
//! stand for one never reached; a body where they differ is refused with an
//! internal error rather than emitted.
//!
//! A `finally` is planned once and walked several times: where it stands, and in a copy at
//! each exit that crosses it. Each copy answers for itself:
//!
//! ```text
//!  try { return a; } finally { let t = make(); eat(own t); }      `t`: one door planned
//!
//!  copy at the `return`     declares `t`, passes its door      compared, then set aside
//!  the `finally` itself     declares `t`, passes its door      compared with the body
//! ```
//!
//! Entry: the planned sets and the door counts of the untouched body
//! (`bindings::door_tally`). Exit: after the walk, the flagged names whose
//! doors differ, each reported once.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::LocalId;

use super::departure_doors::{Door, DoorSlot};
use super::owner_set::OwnerSet;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The doors of the flagged names: how often each was planned, how often the
/// walk reached it.
#[derive(Debug, Default)]
pub(in super::super) struct DoorMarks {
    /// The doors each member of a planned set leaves by.
    planned: HashMap<LocalId, NameDoors>,
    /// The doors of a planned member the walk reached.
    reached: HashMap<LocalId, NameDoors>,
    /// The planned members, door or no door.
    members: HashSet<LocalId>,
    /// The members whose declaration gave them a flag: only those are held to
    /// their doors, since a member withheld at its declaration has no flag to
    /// set and its doors are answered by the withholding.
    enrolled: HashSet<LocalId>,
    /// What the copies of a cleanup missed, over all of them.
    missed_in_copies: Vec<DoorShortfall>,
}

/// What the walk had reached around a copy of a cleanup, put back after it.
#[derive(Debug)]
#[must_use]
pub(in super::super) struct DoorsAroundACopy {
    reached: HashMap<LocalId, NameDoors>,
    enrolled: HashSet<LocalId>,
}

/// The doors one name leaves by: how often it passes each operand slot.
#[derive(Debug, Default, PartialEq, Eq)]
struct NameDoors {
    passes: HashMap<DoorSlot, usize>,
}

impl NameDoors {
    /// Count `times` more passes through `slot`.
    fn pass(&mut self, slot: DoorSlot, times: usize) {
        *self.passes.entry(slot).or_default() += times;
    }

    /// How many passes, every slot together.
    fn total(&self) -> usize {
        self.passes.values().sum()
    }
}

/// A flagged name the walk did not reach exactly the planned doors of.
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
    pub(in super::super) fn planned(sets: &[OwnerSet], counts: &HashMap<Door, usize>) -> Self {
        let mut marks = Self {
            members: sets.iter().flat_map(OwnerSet::members).collect(),
            ..Self::default()
        };
        for (door, times) in counts {
            if marks.members.contains(&door.local) {
                marks
                    .planned
                    .entry(door.local)
                    .or_default()
                    .pass(door.slot, *times);
            }
        }
        marks
    }

    /// Record that the walk reached `door`.
    pub(in super::super) fn note_reached(&mut self, door: Door) {
        if self.members.contains(&door.local) {
            self.reached
                .entry(door.local)
                .or_default()
                .pass(door.slot, 1);
        }
    }

    /// Record that the declaration of `local` gave it a flag.
    pub(in super::super) fn enrol(&mut self, local: LocalId) {
        self.enrolled.insert(local);
    }

    /// Start a copy of a cleanup, which reaches the doors of its own names again.
    pub(in super::super) fn enter_copy(&mut self) -> DoorsAroundACopy {
        DoorsAroundACopy {
            reached: mem::take(&mut self.reached),
            enrolled: mem::take(&mut self.enrolled),
        }
    }

    /// End the copy: the names it declared are held to their doors here, and the walk goes
    /// on with what it had reached `around` it.
    pub(in super::super) fn leave_copy(&mut self, around: DoorsAroundACopy) {
        let missed = self.missed_by_this_walk();
        self.missed_in_copies.extend(missed);
        self.reached = around.reached;
        self.enrolled = around.enrolled;
    }

    /// Each enrolled name whose doors the walk, or a copy, did not reach exactly as
    /// planned, door by door, in id order, once however many copies missed it.
    pub(in super::super) fn shortfalls(&self) -> Vec<DoorShortfall> {
        let mut shortfalls = self.missed_by_this_walk();
        shortfalls.extend(&self.missed_in_copies);
        shortfalls.sort_by_key(|shortfall| shortfall.local);
        shortfalls.dedup_by_key(|shortfall| shortfall.local);
        shortfalls
    }

    fn missed_by_this_walk(&self) -> Vec<DoorShortfall> {
        self.enrolled
            .iter()
            .filter(|local| self.planned.get(local) != self.reached.get(local))
            .map(|local| DoorShortfall {
                local: *local,
                planned: self.planned.get(local).map_or(0, NameDoors::total),
                reached: self.reached.get(local).map_or(0, NameDoors::total),
            })
            .collect()
    }
}

impl Walker<'_> {
    /// Refuse the body when the walk did not reach every planned door of a
    /// flagged name: one door unmarked is a value its new holder and the exit
    /// both release.
    pub(in super::super) fn check_door_marks(&mut self) {
        for shortfall in self.drop_flags.door_marks().shortfalls() {
            self.errors.push(SemanticError::drop_flag_door_unreached(
                shortfall.local,
                shortfall.planned,
                shortfall.reached,
                self.fn_span,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::departure_doors::Passage;
    use super::*;

    const OWNER: LocalId = LocalId::new(1);
    const ALIAS: LocalId = LocalId::new(2);
    const STRANGER: LocalId = LocalId::new(9);

    fn door(local: LocalId, slot: DoorSlot) -> Door {
        Door {
            slot,
            local,
            passage: Passage::Always,
        }
    }

    /// `OWNER` leaves as call argument 0 and through a store; `ALIAS` through
    /// a store.
    fn marks() -> DoorMarks {
        let set = OwnerSet {
            owner: OWNER,
            aliases: vec![ALIAS],
            joined: Vec::new(),
            adopted_by: None,
            parted: Vec::new(),
        };
        let counts = HashMap::from([
            (door(OWNER, DoorSlot::CallArg(0)), 1),
            (door(OWNER, DoorSlot::StoredValue), 1),
            (door(ALIAS, DoorSlot::StoredValue), 1),
        ]);
        DoorMarks::planned(&[set], &counts)
    }

    #[test]
    fn test_door_marks_every_door_reached_leaves_no_shortfall() {
        let mut marks = marks();
        marks.enrol(OWNER);
        marks.note_reached(door(OWNER, DoorSlot::CallArg(0)));
        marks.note_reached(door(OWNER, DoorSlot::StoredValue));
        marks.note_reached(door(STRANGER, DoorSlot::StoredValue));
        assert!(marks.shortfalls().is_empty());
    }

    #[test]
    fn test_door_marks_a_door_never_reached_is_a_shortfall() {
        let mut marks = marks();
        marks.enrol(OWNER);
        marks.enrol(ALIAS);
        marks.note_reached(door(OWNER, DoorSlot::CallArg(0)));
        marks.note_reached(door(OWNER, DoorSlot::StoredValue));
        assert_eq!(
            marks.shortfalls(),
            vec![DoorShortfall {
                local: ALIAS,
                planned: 1,
                reached: 0,
            }]
        );
    }

    /// The counts match and the doors do not: one door marked twice stands for
    /// another the walk never reached.
    #[test]
    fn test_door_marks_a_door_reached_twice_does_not_stand_for_a_missed_one() {
        let mut marks = marks();
        marks.enrol(OWNER);
        marks.note_reached(door(OWNER, DoorSlot::CallArg(0)));
        marks.note_reached(door(OWNER, DoorSlot::CallArg(0)));
        assert_eq!(
            marks.shortfalls(),
            vec![DoorShortfall {
                local: OWNER,
                planned: 2,
                reached: 2,
            }]
        );
    }

    /// The one door of `ALIAS`, reached where a copy of the cleanup declares it.
    fn walk_a_copy(marks: &mut DoorMarks, doors: &[Door]) {
        let around = marks.enter_copy();
        marks.enrol(ALIAS);
        for door in doors {
            marks.note_reached(*door);
        }
        marks.leave_copy(around);
    }

    #[test]
    fn test_door_marks_each_copy_of_a_cleanup_reaches_the_planned_doors_once() {
        let stored = door(ALIAS, DoorSlot::StoredValue);
        let mut marks = marks();
        walk_a_copy(&mut marks, &[stored]);
        walk_a_copy(&mut marks, &[stored]);
        marks.enrol(ALIAS);
        marks.note_reached(stored);
        assert!(marks.shortfalls().is_empty());
    }

    /// The `finally` itself reaches the door, which must not hide the copy that did not.
    #[test]
    fn test_door_marks_a_copy_that_misses_a_door_is_a_shortfall() {
        let stored = door(ALIAS, DoorSlot::StoredValue);
        let mut marks = marks();
        walk_a_copy(&mut marks, &[]);
        walk_a_copy(&mut marks, &[stored]);
        marks.enrol(ALIAS);
        marks.note_reached(stored);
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
    fn test_door_marks_a_door_missed_by_every_copy_is_reported_once() {
        let mut marks = marks();
        walk_a_copy(&mut marks, &[]);
        walk_a_copy(&mut marks, &[]);
        marks.enrol(ALIAS);
        assert_eq!(marks.shortfalls().len(), 1);
    }

    /// `OWNER` is declared around the copy: what the copy reaches of it is no door of the
    /// walk that goes on.
    #[test]
    fn test_door_marks_a_copy_leaves_the_names_around_it_as_they_were() {
        let mut marks = marks();
        marks.enrol(OWNER);
        marks.note_reached(door(OWNER, DoorSlot::CallArg(0)));
        walk_a_copy(
            &mut marks,
            &[
                door(OWNER, DoorSlot::StoredValue),
                door(ALIAS, DoorSlot::StoredValue),
            ],
        );
        assert_eq!(marks.shortfalls().len(), 1);
        marks.note_reached(door(OWNER, DoorSlot::StoredValue));
        assert!(marks.shortfalls().is_empty());
    }

    /// A `finally` inside the `finally`: its copy is set aside from the copy around it.
    #[test]
    fn test_door_marks_a_copy_inside_a_copy_is_set_aside_too() {
        let mut marks = marks();
        let around = marks.enter_copy();
        marks.enrol(OWNER);
        marks.note_reached(door(OWNER, DoorSlot::CallArg(0)));
        walk_a_copy(&mut marks, &[door(ALIAS, DoorSlot::StoredValue)]);
        marks.note_reached(door(OWNER, DoorSlot::StoredValue));
        marks.leave_copy(around);
        assert!(marks.shortfalls().is_empty());
    }

    #[test]
    fn test_door_marks_a_name_without_a_flag_is_not_held_to_its_doors() {
        let marks = marks();
        assert!(marks.shortfalls().is_empty());
    }
}
