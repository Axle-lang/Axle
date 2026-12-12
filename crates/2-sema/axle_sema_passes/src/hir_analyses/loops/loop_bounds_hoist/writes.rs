//! What a loop body writes, in the terms the invalidation asks about.
//!
//! A binding is rebound only under its own name.
//!
//! A field slot is written through whatever receiver the store names, and two
//! receivers can be one object (`sum(p, p)` binds both parameters to it), so a
//! store is recorded against the storage it reaches — the root class of the
//! receiver's hierarchy and the field's position in the flattened layout, which
//! a base and a subclass view share — never against the receiver spelled.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::HirProgram;

use super::keys::ArrayKey;

/// Each class mapped to the root of its `base` chain: the one name every view
/// of an inherited field agrees on.
#[derive(Default)]
pub(super) struct ClassFamilies {
    roots: HashMap<TypeId, TypeId>,
}

impl ClassFamilies {
    /// The root of every type's chain, read once per program.
    pub(super) fn of(program: &HirProgram) -> Self {
        let roots = program
            .types
            .iter()
            .filter_map(|(id, _)| {
                let root = program.base_chain(*id).last()?;
                (root != *id).then_some((*id, root))
            })
            .collect();
        Self { roots }
    }

    /// `slot` named by its family rather than by the receiver's own class.
    fn storage(&self, slot: FieldSlot) -> FieldSlot {
        FieldSlot {
            origin: self.roots.get(&slot.origin).copied().unwrap_or(slot.origin),
            index: slot.index,
        }
    }
}

/// The places a loop body writes.
pub(super) struct Mutated<'f> {
    families: &'f ClassFamilies,
    /// `Local` / `Param` keys rebound or address-taken by name.
    bindings: HashSet<ArrayKey>,
    /// Field storage stored to, through any receiver.
    slots: HashSet<FieldSlot>,
}

impl<'f> Mutated<'f> {
    pub(super) fn new(families: &'f ClassFamilies) -> Self {
        Self {
            families,
            bindings: HashSet::new(),
            slots: HashSet::new(),
        }
    }

    /// Record a write to `key`: a binding by name, a field by its storage.
    pub(super) fn record(&mut self, key: ArrayKey) {
        match key {
            ArrayKey::Local(_) | ArrayKey::Param(_) => {
                self.bindings.insert(key);
            }
            ArrayKey::Field { slot, .. } => {
                self.slots.insert(self.families.storage(slot));
            }
        }
    }

    /// Record a store to a field whose receiver no key names (`(*p).data`):
    /// its storage is known even when its owner is not.
    pub(super) fn record_slot(&mut self, slot: FieldSlot) {
        self.slots.insert(self.families.storage(slot));
    }

    /// Whether the binding `key` names was rebound; a field key answers
    /// `false`, since a field is asked through [`Self::stores_to`].
    pub(super) fn rebinds(&self, key: &ArrayKey) -> bool {
        self.bindings.contains(key)
    }

    /// Whether any receiver stored to `slot`'s storage.
    pub(super) fn stores_to(&self, slot: FieldSlot) -> bool {
        self.slots.contains(&self.families.storage(slot))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use super::*;
    use crate::hir_analyses::loop_bounds_hoist::keys::FieldBase;

    fn slot(origin: u32, index: u32) -> FieldSlot {
        FieldSlot {
            origin: TypeId::new(origin),
            index,
        }
    }

    /// `b.samples = short` with `b` and `a` one object: the store is recorded
    /// against the slot, so `a.samples` is invalidated too.
    #[test]
    fn test_mutated_store_through_another_receiver_reaches_the_slot() {
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Field {
            base: FieldBase::Param(axle_hir_core::ids::ParamId::new(1)),
            slot: slot(3, 0),
        });
        assert!(mutated.stores_to(slot(3, 0)));
        assert!(!mutated.stores_to(slot(3, 1)));
    }

    /// A subclass view of a base's field is the same storage.
    #[test]
    fn test_mutated_store_through_a_subclass_view_reaches_the_base_slot() {
        let families = ClassFamilies {
            roots: HashMap::from([(TypeId::new(4), TypeId::new(3))]),
        };
        let mut mutated = Mutated::new(&families);
        mutated.record_slot(slot(4, 0));
        assert!(mutated.stores_to(slot(3, 0)));
    }

    #[test]
    fn test_mutated_binding_is_answered_by_name_only() {
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Local(LocalId::new(2)));
        assert!(mutated.rebinds(&ArrayKey::Local(LocalId::new(2))));
        assert!(!mutated.rebinds(&ArrayKey::Local(LocalId::new(3))));
    }

    /// A store named through the base class reaches the subclass view of the same
    /// field, and a store to a neighbouring slot of that view does not.
    #[test]
    fn test_mutated_store_named_by_the_root_reaches_the_subclass_view() {
        let families = ClassFamilies {
            roots: HashMap::from([(TypeId::new(4), TypeId::new(3))]),
        };
        let mut mutated = Mutated::new(&families);
        mutated.record_slot(slot(3, 0));
        assert!(mutated.stores_to(slot(4, 0)));
        assert!(!mutated.stores_to(slot(4, 1)));
    }

    /// A parameter's rebinding is not a local's of the same number.
    #[test]
    fn test_mutated_param_binding_does_not_answer_for_a_local_of_the_same_number() {
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Param(axle_hir_core::ids::ParamId::new(1)));
        assert!(mutated.rebinds(&ArrayKey::Param(axle_hir_core::ids::ParamId::new(1))));
        assert!(!mutated.rebinds(&ArrayKey::Local(LocalId::new(1))));
    }
}
