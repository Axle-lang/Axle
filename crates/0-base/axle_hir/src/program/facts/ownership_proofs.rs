//! What the program proves about who owns an object: the constructors that keep
//! no copy of their receiver, the enum fields a destructor releases, and the
//! sites that gave a class a second holder.
//!
//! Entry invariant: every table is empty until the pass that owns it ran, and
//! empty is the safe answer for each reader, named on the field. Exit: written
//! through the `HirProgram::set_*` doors, read bare.

use std::collections::HashSet;

use crate::ids::{FunctionId, TypeId};

/// The ownership claims sema concludes once and several passes and lowerers
/// consult, kept together on [`crate::HirProgram::ownership_proofs`].
#[derive(Debug, Clone, Default)]
pub struct OwnershipProofs {
    /// Constructors whose receiver provably outlives no construction: no copy of
    /// `self` reaches a field, a collection, a global, a closure, a launch or a
    /// callee that keeps it, directly or through the `super(…)` chain.
    ///
    /// A constructor that raises leaves its block with no owner, and the
    /// allocation frees it; that release is a use-after-free if `self` was kept.
    /// **Absent is the safe answer**: the block leaks instead. Populated by
    /// `hir_analyses::ctor_self_containment`.
    pub self_contained_ctors: HashSet<FunctionId>,
    /// The sites that decided each class's [`crate::ClassSharing`], sorted: one
    /// row per store that gave an instance a second holder, and one per
    /// obstacle to counting. Empty until `hir_passes::memory::object_sharing` ran,
    /// which reads as "no class was found to need a count". Written through
    /// [`HirProgram::set_sharing_witnesses`]; read by the introspection tools.
    pub sharing_witnesses: Vec<crate::SharingWitness>,
    /// `(holder, flattened field index)` of every enum field whose payload a
    /// destructor releases: the claim that the holder alone owns it.
    ///
    /// Written once, by `hir_builder::synth_dtor`, from the destructors it emits;
    /// the field-store reclaim re-proves the same ownership after the transforms,
    /// and `hir_passes::memory::drop_insertion` refuses the program when that
    /// proof no longer covers a field listed here. Empty keeps every enum payload
    /// unreleased, which leaks and never frees under a live copy.
    pub released_enum_fields: HashSet<(TypeId, u32)>,
}
