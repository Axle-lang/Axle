//! What a loop body writes, in the terms the invalidation asks about.
//!
//! A binding is rebound only under its own name.
//!
//! A field slot is written through whatever receiver the store names, and two
//! receivers can be one object (`sum(p, p)` binds both parameters to it), so a
//! store is recorded against the slot it reaches and never against the receiver
//! spelled.

use std::collections::HashSet;

use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::Binding;
use axle_hir::query::place::Place;

/// The places a loop body writes.
#[derive(Default)]
pub(super) struct Mutated {
    /// The names rebound or address-taken.
    pub(super) names: HashSet<Binding>,
    /// Field slots stored to, through any receiver.
    pub(super) slots: HashSet<FieldSlot>,
}

impl Mutated {
    /// `name` is given another value.
    pub(super) fn record_name(&mut self, name: Binding) {
        self.names.insert(name);
    }

    /// `slot` is stored to, through whatever object the store names.
    pub(super) fn record_slot(&mut self, slot: FieldSlot) {
        self.slots.insert(slot);
    }

    /// The address of `place` is taken: whoever holds it can write there.
    pub(super) fn record_address_of(&mut self, place: &Place) {
        match place.fields.last() {
            Some(slot) => self.record_slot(*slot),
            None => self.names.extend(place.root.binding()),
        }
    }

    /// Whether `place` may name another value after the body ran: its root was
    /// rebound, or a field of its chain was stored to through any object.
    pub(super) fn reaches(&self, place: &Place) -> bool {
        let rebound = |name| self.names.contains(&name);
        place.root.binding().is_some_and(rebound)
            || place.fields.iter().any(|slot| self.slots.contains(slot))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{LocalId, ParamId, TypeId};
    use axle_hir_core::positions::FieldIndex;

    use axle_hir::query::place::PlaceRoot;

    use super::*;

    const LOCAL: Binding = Binding::Local(LocalId::new(3));
    const PARAM: Binding = Binding::Param(ParamId::new(3));
    const LUMA: FieldSlot = FieldSlot {
        origin: TypeId::new(1),
        index: FieldIndex::new(7),
    };
    const SAMPLES: FieldSlot = FieldSlot {
        origin: TypeId::new(2),
        index: FieldIndex::new(0),
    };

    fn place(root: PlaceRoot, fields: &[FieldSlot]) -> Place {
        Place {
            root,
            fields: fields.to_vec(),
        }
    }

    fn of(name: Binding, fields: &[FieldSlot]) -> Place {
        place(PlaceRoot::Name(name), fields)
    }

    #[test]
    fn test_mutated_name_reaches_every_place_rooted_at_it() {
        let mut mutated = Mutated::default();
        mutated.record_name(LOCAL);
        assert!(mutated.reaches(&of(LOCAL, &[])));
        assert!(mutated.reaches(&of(LOCAL, &[LUMA, SAMPLES])));
        assert!(!mutated.reaches(&place(PlaceRoot::Receiver, &[SAMPLES])));
    }

    /// A parameter's rebinding is not a local's of the same number.
    #[test]
    fn test_mutated_param_does_not_answer_for_a_local_of_the_same_number() {
        let mut mutated = Mutated::default();
        mutated.record_name(PARAM);
        assert!(mutated.reaches(&of(PARAM, &[])));
        assert!(!mutated.reaches(&of(LOCAL, &[])));
    }

    /// `b.samples = short` with `b` and `a` one object: the store is recorded against
    /// the slot, so `a.samples` is reached too.
    #[test]
    fn test_mutated_slot_reaches_the_field_through_any_object() {
        let mut mutated = Mutated::default();
        mutated.record_slot(SAMPLES);
        assert!(mutated.reaches(&of(LOCAL, &[SAMPLES])));
        assert!(mutated.reaches(&of(PARAM, &[SAMPLES])));
        assert!(!mutated.reaches(&of(LOCAL, &[LUMA])));
        assert!(!mutated.reaches(&of(LOCAL, &[])));
    }

    /// Storing to `rows.luma` swaps the object `rows.luma.samples` was read from.
    #[test]
    fn test_mutated_slot_in_the_middle_of_a_chain_reaches_its_end() {
        let mut mutated = Mutated::default();
        mutated.record_slot(LUMA);
        assert!(mutated.reaches(&of(LOCAL, &[LUMA, SAMPLES])));
    }

    #[test]
    fn test_mutated_address_of_a_field_leaves_its_object_alone() {
        let mut mutated = Mutated::default();
        mutated.record_address_of(&of(LOCAL, &[LUMA, SAMPLES]));
        assert!(mutated.reaches(&of(PARAM, &[SAMPLES])));
        assert!(!mutated.reaches(&of(LOCAL, &[LUMA])));
        mutated.record_address_of(&of(LOCAL, &[]));
        assert!(mutated.reaches(&of(LOCAL, &[LUMA])));
    }
}
