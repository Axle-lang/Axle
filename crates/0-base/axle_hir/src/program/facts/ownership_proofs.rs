//! The program-wide ownership claims sema concludes once — sharing witnesses
//! and field payload ownership — for the passes and lowerers that consult them.

use std::collections::HashSet;

use axle_hir_core::verdict::FieldSlot;

use super::enum_teardown::PayloadField;

/// The ownership claims sema concludes once and several passes and lowerers
/// consult, kept together on [`crate::program::HirProgram::ownership_proofs`].
#[derive(Debug, Clone, Default)]
pub struct OwnershipProofs {
    /// The sites that decided each class's [`axle_hir_core::verdict::ClassSharing`], sorted: one
    /// row per store that gave an instance a second holder, and one per
    /// obstacle to counting. Empty until `hir_analyses::memory::object_sharing` ran,
    /// which reads as "no class was found to need a count". Written through
    /// [`HirProgram::set_sharing_witnesses`]; read by the introspection tools.
    ///
    /// [`HirProgram::set_sharing_witnesses`]: crate::program::HirProgram::set_sharing_witnesses
    pub sharing_witnesses: Vec<axle_hir_core::verdict::SharingWitness>,
    /// What each field owns of the payload it holds, decided once by
    /// `synth_destructors` before it writes any destructor. `None` until it ran. Read
    /// through [`Self::owns_string_field`] and [`Self::slots_may_be_shared`], so
    /// the destructor and the overwrite reclaim of the same field cannot answer
    /// differently. Written through [`HirProgram::set_field_payloads`].
    ///
    /// [`HirProgram::set_field_payloads`]: crate::program::HirProgram::set_field_payloads
    pub field_payloads: Option<FieldPayloadOwnership>,
    /// The enum payloads whose array may hold an object another owner releases, so the
    /// enum frees the array and leaves its slots. Decided by `drop_insertion` before it
    /// releases any enum; empty until then, which a reader of what a release *may* run
    /// takes as the widest answer. Written through
    /// [`HirProgram::set_shared_payload_arrays`].
    ///
    /// [`HirProgram::set_shared_payload_arrays`]: crate::program::HirProgram::set_shared_payload_arrays
    pub shared_payload_arrays: HashSet<PayloadField>,
}

/// The two payload facts a field's teardown reads beyond its type, keyed by
/// the field's [`FieldSlot`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldPayloadOwnership {
    /// Every `string` field whose value is an allocation the object owns.
    pub owned_strings: HashSet<FieldSlot>,
    /// Every array field some store fills with an element that is not a unique
    /// owner, so the field's slots may sit in another owner too.
    pub shared_slots: HashSet<FieldSlot>,
}

impl OwnershipProofs {
    /// `true` when the `string` field `key` owns its buffer. Before the
    /// decision ran the answer is `false`: a leak, never a free of a literal.
    pub fn owns_string_field(&self, key: FieldSlot) -> bool {
        self.field_payloads
            .as_ref()
            .is_some_and(|payloads| payloads.owned_strings.contains(&key))
    }

    /// `true` when a slot of the array field `key` may also sit in another
    /// owner. Before the decision ran the answer is `true`: the walk is
    /// withheld and the elements leak, never a second release.
    pub fn slots_may_be_shared(&self, key: FieldSlot) -> bool {
        self.field_payloads
            .as_ref()
            .is_none_or(|payloads| payloads.shared_slots.contains(&key))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::positions::FieldIndex;

    use super::*;

    const FIELD: FieldSlot = FieldSlot {
        origin: TypeId::new(1),
        index: FieldIndex::new(0),
    };

    /// Before the decision ran, each door answers in its safe direction.
    #[test]
    fn test_field_payloads_undecided_answers_conservatively() {
        let proofs = OwnershipProofs::default();
        assert!(!proofs.owns_string_field(FIELD));
        assert!(proofs.slots_may_be_shared(FIELD));
    }

    /// Once decided, each door reads the decision.
    #[test]
    fn test_field_payloads_decided_answers_from_the_decision() {
        let proofs = OwnershipProofs {
            field_payloads: Some(FieldPayloadOwnership {
                owned_strings: HashSet::from([FIELD]),
                shared_slots: HashSet::new(),
            }),
            ..Default::default()
        };
        assert!(proofs.owns_string_field(FIELD));
        assert!(!proofs.slots_may_be_shared(FIELD));
    }
}
