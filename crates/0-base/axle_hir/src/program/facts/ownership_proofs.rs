//! What the program proves about who owns an object: the sites that gave a
//! class a second holder.
//!
//! Entry invariant: every table is empty until the pass that owns it ran, and
//! empty is the safe answer for each reader, named on the field. Exit: written
//! through the `HirProgram::set_*` doors, read bare.

/// The ownership claims sema concludes once and several passes and lowerers
/// consult, kept together on [`crate::HirProgram::ownership_proofs`].
#[derive(Debug, Clone, Default)]
pub struct OwnershipProofs {
    /// The sites that decided each class's [`crate::ClassSharing`], sorted: one
    /// row per store that gave an instance a second holder, and one per
    /// obstacle to counting. Empty until `hir_passes::memory::object_sharing` ran,
    /// which reads as "no class was found to need a count". Written through
    /// [`HirProgram::set_sharing_witnesses`]; read by the introspection tools.
    pub sharing_witnesses: Vec<crate::SharingWitness>,
}
