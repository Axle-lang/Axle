//! Which objects of an array may be released while a body still reads them.
//!
//! Entry: the finished walk of one body, and what every function of the program may
//! rebind or release ([`ViewLife`]). Exit: the places that body refuses.
//!
//! Three things keep an object of an array in use past the expression that reads its slot:
//!
//! ```text
//!  let k = shelf.cells[i];        a name        until its last read
//!  for (c of shelf.cells) { }     a loop        until it ends
//!  look(shelf.cells);             a lend        until the callee returns
//! ```
//!
//! Each is safe as long as nothing meanwhile stores into the slot, replaces the array, or
//! releases the object that holds the field. Only its own body releases an object of a local
//! array.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::verdict::FieldSlot;

use crate::hir_passes::memory::caller_reach::{FieldPart, ViewLife};

use super::reclaim_lends::LentObjects;
use super::reclaim_proof::{NamedSlot, OwnershipScan, Place};

impl OwnershipScan<'_> {
    /// Every place `function`, the body of this walk, refuses: those an appearance
    /// refused, and those it may release while it still reads one of their objects.
    pub(super) fn places_refused_by(self, function: FunctionId, life: &mut ViewLife) -> Vec<Place> {
        let mut refused: Vec<Place> = self.rejected.into_iter().collect();
        for slot in self.named {
            if slot.may_be_lost_in(function, life) {
                refused.push(slot.place);
            }
        }
        for (name, place) in self.walks {
            if place.may_be_replaced_under(function, name, life) {
                refused.push(place);
            }
        }
        for lend in self.lent {
            if lend.may_be_lost(life) {
                refused.push(Place::Field(lend.field));
            }
        }
        refused
    }

    /// The local arrays this body refuses: those an appearance refused, and those it both
    /// names an object of and stores into, since the name may still be read when the store
    /// releases the object. No other body releases an object of a local array.
    pub(super) fn places_refused_in_its_own_body(self) -> HashSet<Place> {
        let named = self.named.iter().map(|slot| slot.place);
        let named_then_stored = named.filter(|place| self.stored_here.contains(place));
        let mut refused = self.rejected;
        refused.extend(named_then_stored);
        refused
    }
}

impl Place {
    /// The field this place is, `None` for a local.
    fn as_field(self) -> Option<FieldSlot> {
        match self {
            Place::Field(field) => Some(field),
            Place::Local(_) => None,
        }
    }

    /// Whether the whole array may be released in `function` while `name` still leads to
    /// it: by a store over the field, or with its holder.
    fn may_be_replaced_under(
        self,
        function: FunctionId,
        name: LocalId,
        life: &mut ViewLife,
    ) -> bool {
        let Some(field) = self.as_field() else {
            return true;
        };
        life.may_release_a_holder_under(function, name)
            || life.may_rebind_under(function, name, FieldPart::Whole(field))
    }
}

impl NamedSlot {
    /// Whether the object may be released in `function` while its name is alive: by a
    /// store into the slot, by one that replaces the array, or with the holder of both.
    fn may_be_lost_in(&self, function: FunctionId, life: &mut ViewLife) -> bool {
        let Some(field) = self.place.as_field() else {
            return true;
        };
        self.place.may_be_replaced_under(function, self.name, life)
            || life.may_rebind_under(function, self.name, FieldPart::Element(field))
    }
}

impl LentObjects {
    /// Whether the callee may release, while it runs, an object it was lent: by a store into
    /// the field, or with the holder of it.
    fn may_be_lost(&self, life: &mut ViewLife) -> bool {
        life.may_release_a_holder(self.callee)
            || life.may_rebind(self.callee, FieldPart::Whole(self.field))
            || life.may_rebind(self.callee, FieldPart::Element(self.field))
    }
}
