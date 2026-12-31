//! The release a value owes once a launch hands it to a worker: one answer for
//! an argument the task is handed and for the result a `Thread` entry returns.
//!
//! Entry: the program's type tables. Exit: answers only — nothing here writes
//! the HIR. Both readers (the escape pass's argument handover and
//! `thread_result_release`) ask the same question of the same shapes, so the
//! classification lives once; an argument and a result of one type cannot be given two
//! different releases.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, ElementOwnership, HandedRelease, SlotDropKind, ValueRelease,
};

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

use super::proofs::ResultOwner;

/// The declared types a release is read against, gathered once per pass.
pub(crate) struct DeclaredShapes {
    classes: HashSet<TypeId>,
    structs: HashSet<TypeId>,
    traits: HashSet<TypeId>,
}

impl DeclaredShapes {
    pub(crate) fn of(program: &HirProgram) -> Self {
        Self {
            classes: program.type_ids_where(|def| matches!(def, HirTypeDef::Class { .. })),
            structs: program.type_ids_where(|def| matches!(def, HirTypeDef::Struct { .. })),
            traits: program.trait_ids(),
        }
    }

    /// These types beside the two tables the program keeps itself.
    pub(crate) fn shapes<'a>(
        &'a self,
        destructors: &'a HashSet<TypeId>,
        handles: &'a HashSet<TypeId>,
    ) -> ReleaseShapes<'a> {
        ReleaseShapes {
            destructors,
            classes: &self.classes,
            structs: &self.structs,
            traits: &self.traits,
            handles,
        }
    }
}

/// The type tables [`release_of`] reads, borrowed.
#[derive(Clone, Copy)]
pub(crate) struct ReleaseShapes<'a> {
    /// The classes and structs with a registered destructor.
    pub(crate) destructors: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a class.
    pub(crate) classes: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct.
    pub(crate) structs: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a trait: a bare `Job` is `User(trait)`, and
    /// only an applied trait is a [`HirType::TraitObject`].
    pub(crate) traits: &'a HashSet<TypeId>,
    /// The stdlib handle classes — a registry index, not storage.
    pub(crate) handles: &'a HashSet<TypeId>,
}

/// The release the launching frame would run for a value of type `ty`, now owed
/// by the worker; `None` for a shape with no release of its own.
///
/// A `T[]`'s slots are released only where no proof is needed — a `Shared<U>`
/// slot always holds a count of its own — because the frame's element walk is
/// granted only against a proof the frame no longer holds once the buffer has
/// crossed a launch.
pub(crate) fn release_of(ty: &HirType, shapes: ReleaseShapes<'_>) -> Option<HandedRelease> {
    match ty {
        HirType::String => Some(HandedRelease::String),
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(HandedRelease::Array(ArrayElementCleanup::classify(
            elem,
            |class| shapes.destructors.contains(&class),
            ElementOwnership::borrowed(),
        ))),
        HirType::HeapOwned(inner) => match inner.as_ref() {
            HirType::User(class)
                if shapes.classes.contains(class) && !shapes.handles.contains(class) =>
            {
                Some(HandedRelease::Object(Some(*class)))
            }
            behind_the_owner => trait_release(behind_the_owner, shapes),
        },
        HirType::User(id) if shapes.structs.contains(id) && shapes.destructors.contains(id) => {
            Some(HandedRelease::Struct(*id))
        }
        other => trait_release(other, shapes),
    }
}

/// The release owed to a `value` that `callee` returned and nobody consumed;
/// `None` when it may still be somebody else's, or needs no release.
///
/// An array answers through the callee's own stamp, which carries the proof
/// about its slots beside the one about its buffer. Every other type is read
/// against `owner`.
pub(crate) fn release_of_result(
    value: &HirType,
    owner: ResultOwner,
    callee: Option<&HirFunction>,
    handles: &HashSet<TypeId>,
) -> Option<ValueRelease> {
    let returned_array = callee.and_then(HirFunction::returned_array_release);
    returned_array.or_else(|| match owner {
        ResultOwner::Consumer => SlotDropKind::of_value(value, handles).map(ValueRelease::Slot),
        ResultOwner::Unproven => None,
    })
}

/// The release of a value typed by a trait, applied (`TraitObject`) or bare
/// (`User(trait)`), owned or not: the worker releases through the trait's
/// destructor slot either way. `None` for every other shape.
fn trait_release(ty: &HirType, shapes: ReleaseShapes<'_>) -> Option<HandedRelease> {
    match ty {
        HirType::User(id) if shapes.traits.contains(id) => Some(HandedRelease::Trait(*id)),
        HirType::TraitObject { trait_id, .. } => Some(HandedRelease::Trait(*trait_id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOB: TypeId = TypeId::new(4);

    fn release_of_with_job_a_trait(ty: &HirType) -> Option<HandedRelease> {
        let traits = HashSet::from([JOB]);
        let none = HashSet::new();
        release_of(
            ty,
            ReleaseShapes {
                destructors: &none,
                classes: &none,
                structs: &none,
                traits: &traits,
                handles: &none,
            },
        )
    }

    #[test]
    fn test_release_of_a_bare_trait_value_is_the_tag_dispatch() {
        assert_eq!(
            release_of_with_job_a_trait(&HirType::User(JOB)),
            Some(HandedRelease::Trait(JOB))
        );
    }

    #[test]
    fn test_release_of_an_owned_bare_trait_value_is_the_tag_dispatch() {
        let owned = HirType::HeapOwned(Box::new(HirType::User(JOB)));
        assert_eq!(
            release_of_with_job_a_trait(&owned),
            Some(HandedRelease::Trait(JOB))
        );
    }

    #[test]
    fn test_release_of_a_type_no_table_names_is_none() {
        assert_eq!(
            release_of_with_job_a_trait(&HirType::User(TypeId::new(9))),
            None
        );
    }
}
