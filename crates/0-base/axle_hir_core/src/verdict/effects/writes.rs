//! What a call to a function may write in memory its caller can see.
//!
//! One summary per function, read by the passes that keep a fact about the
//! caller's memory alive across a call: the relational field barrier, the
//! `preserves_caller_locals` stamp and the loop-bounds hoist. [`FieldSlot`]
//! is the unit those readers file a field store under.
//!
//! The three readers want three strengths of one answer, so the summary is
//! graded rather than a bit: a reader that only survives a callee writing
//! nothing reads [`CalleeWrites::is_nothing`], one that can account for scalar
//! stores reads [`CalleeWrites::stored_slots`].

use std::collections::BTreeSet;

use crate::ids::TypeId;
use crate::positions::FieldIndex;

/// A field's storage: the class that declares it and its position in that
/// class's flattened layout. Two receivers may be one object, so a store is
/// told apart by the slot it fills, never by the place spelled in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FieldSlot {
    /// The class the field access is typed against.
    pub origin: TypeId,
    /// The field's index in `origin`'s flattened layout.
    pub index: FieldIndex,
}

/// The slots of a summary that stores none, borrowed by [`CalleeWrites::stored_slots`].
static NO_SLOTS: BTreeSet<FieldSlot> = BTreeSet::new();

/// What running a function's body may write outside its own frame,
/// transitively over everything it calls.
///
/// A lattice of three heights, joined with [`Self::join`]: `Nothing` below,
/// `Anything` above, and scalar stores in between, ordered by their slot sets.
///
/// The default is the top, because the mistake is asymmetric: a function
/// wrongly held to write nothing lets a reader keep a cached load, a bounds
/// relation or a hoisted precheck across a call that changed what they rest
/// on, which is an out-of-bounds access or a stale value; one wrongly held to
/// write anything costs that optimisation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CalleeWrites {
    /// Stores nothing outside its own frame and releases nothing.
    Nothing,
    /// Stores only scalars: into these field slots of class objects, and into
    /// elements of array-typed places. Frees, reallocates and re-points
    /// nothing, so no array moves and no array's length changes.
    ScalarStores {
        /// The field slots the stores fill. An element store names none: it
        /// lands inside a buffer, above the header that holds the length.
        slots: BTreeSet<FieldSlot>,
    },
    /// Anything, including a summary nobody computed.
    #[default]
    Anything,
}

impl CalleeWrites {
    /// The least summary covering both `self` and `other`: what a body that
    /// does both may write.
    #[must_use]
    pub fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (CalleeWrites::Anything, _) | (_, CalleeWrites::Anything) => CalleeWrites::Anything,
            (CalleeWrites::Nothing, kept) | (kept, CalleeWrites::Nothing) => kept.clone(),
            (
                CalleeWrites::ScalarStores { slots: mine },
                CalleeWrites::ScalarStores { slots: theirs },
            ) => CalleeWrites::ScalarStores {
                slots: mine.union(theirs).copied().collect(),
            },
        }
    }

    /// Whether a call writes nothing its caller can observe and frees nothing.
    pub fn is_nothing(&self) -> bool {
        matches!(self, CalleeWrites::Nothing)
    }

    /// The field slots a call may store scalars into, or `None` when it may
    /// write anything. Empty for a function that writes nothing.
    pub fn stored_slots(&self) -> Option<&BTreeSet<FieldSlot>> {
        match self {
            CalleeWrites::Nothing => Some(&NO_SLOTS),
            CalleeWrites::ScalarStores { slots } => Some(slots),
            CalleeWrites::Anything => None,
        }
    }

    /// One scalar store into `slot`.
    pub fn scalar_field(slot: FieldSlot) -> Self {
        CalleeWrites::ScalarStores {
            slots: BTreeSet::from([slot]),
        }
    }

    /// One scalar store into an element of an array-typed place.
    pub fn scalar_element() -> Self {
        CalleeWrites::ScalarStores {
            slots: BTreeSet::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(index: u32) -> FieldSlot {
        FieldSlot {
            origin: TypeId::new(3),
            index: FieldIndex::new(index),
        }
    }

    #[test]
    fn test_join_nothing_is_the_identity() {
        let stores = CalleeWrites::scalar_field(slot(1));
        assert_eq!(CalleeWrites::Nothing.join(&stores), stores);
        assert_eq!(stores.join(&CalleeWrites::Nothing), stores);
        assert_eq!(
            CalleeWrites::Nothing.join(&CalleeWrites::Nothing),
            CalleeWrites::Nothing
        );
    }

    #[test]
    fn test_join_scalar_stores_unions_the_slots() {
        let joined = CalleeWrites::scalar_field(slot(1)).join(&CalleeWrites::scalar_field(slot(2)));
        assert_eq!(
            joined.stored_slots(),
            Some(&BTreeSet::from([slot(1), slot(2)]))
        );
    }

    #[test]
    fn test_join_anything_absorbs_every_level() {
        for level in [
            CalleeWrites::Nothing,
            CalleeWrites::scalar_element(),
            CalleeWrites::Anything,
        ] {
            assert_eq!(level.join(&CalleeWrites::Anything), CalleeWrites::Anything);
            assert_eq!(CalleeWrites::Anything.join(&level), CalleeWrites::Anything);
        }
    }

    /// An unstamped function is read as writing anything: the direction that
    /// keeps every cache, relation and guard.
    #[test]
    fn test_default_summary_writes_anything() {
        assert_eq!(CalleeWrites::default(), CalleeWrites::Anything);
        assert_eq!(CalleeWrites::default().stored_slots(), None);
        assert!(!CalleeWrites::default().is_nothing());
    }

    #[test]
    fn test_stored_slots_of_nothing_is_empty_and_an_element_store_names_no_slot() {
        assert_eq!(CalleeWrites::Nothing.stored_slots(), Some(&BTreeSet::new()));
        assert_eq!(
            CalleeWrites::scalar_element().stored_slots(),
            Some(&BTreeSet::new())
        );
        assert!(!CalleeWrites::scalar_element().is_nothing());
    }
}
