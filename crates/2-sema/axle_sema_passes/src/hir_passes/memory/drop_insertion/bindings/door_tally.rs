//! How many doors each local of a body leaves by, and which of them a drop flag
//! can answer for: the planner's half of the agreement the walk is held to.
//!
//! The collector over the untouched body notes every door the table lists
//! (`bindings::departure_doors`) where it meets it. A name every door of which
//! the walk marks in place is flaggable, and the number of its doors is what
//! the walk must reach (`Walker::check_door_marks`).
//!
//! Entry: the doors of each node, with where the node sits. Exit: the flaggable
//! names and the count of each one's doors.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use super::departure_doors::{Door, Markable};

/// Whether the object an allocation builds is ever torn down by this body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum ObjectTeardown {
    /// The node is no allocation, or its object's teardown runs.
    Runs,
    /// The object is bound under a name whose teardown is withheld: nothing
    /// takes the arguments over, so no door at the node moves anything.
    Never,
}

/// Where a door sits, from the walk's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum DoorReach {
    /// In code the walk reads in place, where it can set a flag.
    Marked,
    /// Inside a deferred body, a closure or a launch.
    Unmarked,
}

/// The doors of one body, per local.
#[derive(Debug, Default)]
pub(in super::super) struct DoorTally {
    /// Every markable door each local leaves by.
    every: HashMap<LocalId, usize>,
    /// The same doors, each by its slot: what the walk must reach one by one.
    by_door: HashMap<Door, usize>,
    /// The doors of [`Self::every`] the walk reaches in place.
    marked: HashMap<LocalId, usize>,
    /// The locals leaving by a door no flag can answer for.
    refused: HashSet<LocalId>,
}

impl DoorTally {
    /// Note the doors of one node.
    ///
    /// A door of an object never torn down refuses its name a flag: the table
    /// lists it, so the walk would set the flag there, while the value stays.
    pub(in super::super) fn note(
        &mut self,
        doors: Vec<Door>,
        object: ObjectTeardown,
        reach: DoorReach,
    ) {
        for door in doors {
            match (object, door.markable()) {
                (ObjectTeardown::Runs, Markable::InPlace) => {
                    *self.every.entry(door.local).or_default() += 1;
                    *self.by_door.entry(door).or_default() += 1;
                    if reach == DoorReach::Marked {
                        *self.marked.entry(door.local).or_default() += 1;
                    }
                }
                (ObjectTeardown::Never, _) | (ObjectTeardown::Runs, Markable::Never) => {
                    self.refused.insert(door.local);
                }
            }
        }
    }

    /// The names every door of which the walk marks.
    pub(in super::super) fn flaggable(&self) -> HashSet<LocalId> {
        self.every
            .iter()
            .filter(|(local, count)| self.marked.get(*local) == Some(*count))
            .map(|(local, _)| *local)
            .filter(|local| !self.refused.contains(local))
            .collect()
    }

    /// How many times each door is passed, once the body is read.
    pub(in super::super) fn into_counts(self) -> HashMap<Door, usize> {
        self.by_door
    }
}

#[cfg(test)]
mod tests {
    use super::super::departure_doors::{DoorSlot, Passage};
    use super::*;

    const NAME: LocalId = LocalId::new(4);

    fn door(slot: DoorSlot) -> Door {
        Door {
            slot,
            local: NAME,
            passage: Passage::Always,
        }
    }

    #[test]
    fn test_door_tally_a_name_whose_every_door_is_marked_is_flaggable() {
        let mut tally = DoorTally::default();
        tally.note(
            vec![door(DoorSlot::StoredValue), door(DoorSlot::CallArg(0))],
            ObjectTeardown::Runs,
            DoorReach::Marked,
        );
        assert!(tally.flaggable().contains(&NAME));
        let counts = tally.into_counts();
        assert_eq!(counts.get(&door(DoorSlot::StoredValue)), Some(&1));
        assert_eq!(counts.get(&door(DoorSlot::CallArg(0))), Some(&1));
    }

    #[test]
    fn test_door_tally_a_door_the_walk_does_not_mark_refuses_the_flag() {
        let mut tally = DoorTally::default();
        tally.note(
            vec![door(DoorSlot::CallArg(0))],
            ObjectTeardown::Runs,
            DoorReach::Marked,
        );
        tally.note(
            vec![door(DoorSlot::StoredValue)],
            ObjectTeardown::Runs,
            DoorReach::Unmarked,
        );
        assert!(!tally.flaggable().contains(&NAME));
    }

    #[test]
    fn test_door_tally_a_launch_or_an_object_never_torn_down_refuses_the_flag() {
        let mut launched = DoorTally::default();
        launched.note(
            vec![door(DoorSlot::CallArg(0))],
            ObjectTeardown::Runs,
            DoorReach::Marked,
        );
        launched.note(
            vec![door(DoorSlot::LaunchArg(0))],
            ObjectTeardown::Runs,
            DoorReach::Marked,
        );
        assert!(!launched.flaggable().contains(&NAME));
        let mut kept = DoorTally::default();
        kept.note(
            vec![door(DoorSlot::CallArg(0))],
            ObjectTeardown::Runs,
            DoorReach::Marked,
        );
        kept.note(
            vec![door(DoorSlot::CtorArg(0))],
            ObjectTeardown::Never,
            DoorReach::Marked,
        );
        assert!(!kept.flaggable().contains(&NAME));
    }
}
