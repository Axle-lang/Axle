//! The release a value owes once a launch hands it to a worker: one answer for
//! an argument the task is handed and for the result a `Thread` entry returns.
//!
//! Entry: the program's type tables. Exit: answers only — nothing here writes
//! the HIR. Both readers (the escape pass's argument handover and its thread
//! result walk) ask the same question of the same shapes, so the classification
//! lives once; an argument and a result of one type cannot be given two
//! different releases.

use std::collections::HashSet;

use axle_hir::{ArrayElementCleanup, ArraySize, ElementOwnership, HandedRelease, HirType, TypeId};

/// The type tables [`release_of`] reads, borrowed.
#[derive(Clone, Copy)]
pub(crate) struct ReleaseShapes<'a> {
    /// The classes and structs with a registered destructor.
    pub(crate) destructors: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a class.
    pub(crate) classes: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct.
    pub(crate) structs: &'a HashSet<TypeId>,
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
            _ => None,
        },
        HirType::User(id) if shapes.structs.contains(id) && shapes.destructors.contains(id) => {
            Some(HandedRelease::Struct(*id))
        }
        _ => None,
    }
}
