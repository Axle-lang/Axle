//! What the program knows about a class-shaped value, for the element
//! classifier that must tell a heap class from an inline type or a handle.
//!
//! The four answers travel together — every caller that can answer one holds
//! the program's type table, its trait set and its destructor registry — so
//! they are one named group rather than four positionals of the same closure
//! type (CONV-014). The struct lives under `ty` because each field answers a
//! **type** question; [`crate::ArrayElementCleanup`] consumes them.
//!
//! `HirType` alone cannot answer any of them: a `User(TypeId)` names a class, a
//! struct, an enum, an exception and a trait alike, and only the type table
//! says which.

use std::collections::HashSet;

use crate::{HirType, HirTypeDef, TypeId};

/// `true` when `id` names a heap class: a `Class` definition whose instance
/// lives behind a pointer, not an inline struct/enum and not a stdlib handle
/// (whose value is a registry index).
pub fn is_heap_class(
    types: &[(TypeId, HirTypeDef)],
    handle_classes: &HashSet<TypeId>,
    id: TypeId,
) -> bool {
    !handle_classes.contains(&id)
        && matches!(
            types.get(id.0 as usize).map(|(_, def)| def),
            Some(HirTypeDef::Class { .. })
        )
}

/// `true` when `id` names a struct: a value laid out where it is held, with no
/// allocation of its own behind it.
pub fn is_struct_value(types: &[(TypeId, HirTypeDef)], id: TypeId) -> bool {
    matches!(
        types.get(id.0 as usize).map(|(_, def)| def),
        Some(HirTypeDef::Struct { .. })
    )
}

/// `true` when `id` names an enum with at least one payload field that owns a
/// resource ([`crate::HirType::enum_payload_owns_resource`]) — the enums whose
/// values need a tag-keyed release wherever they die.
pub fn is_owning_enum(types: &[(TypeId, HirTypeDef)], id: TypeId) -> bool {
    match types.get(id.0 as usize).map(|(_, def)| def) {
        Some(HirTypeDef::Enum { variants, .. }) => variants
            .iter()
            .any(|v| v.fields.iter().any(|t| t.enum_payload_owns_resource())),
        Some(
            HirTypeDef::Class { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. },
        )
        | None => false,
    }
}

/// What the program knows about a class-shaped element.
pub struct ElementClassFacts<D, T, H, V> {
    /// Whether the class owns a destructor, explicit or synthesised.
    pub has_dtor: D,
    /// Whether the id names a trait rather than a concrete class.
    pub is_trait: T,
    /// Whether the id names a heap class whose instance lives behind a pointer
    /// — a [`HirTypeDef::Class`] that is not a stdlib handle.
    pub is_heap_class: H,
    /// Whether the id names a struct, whose value is laid out in the slot
    /// itself — [`is_struct_value`].
    pub is_struct_value: V,
}

impl<D, T, H, V> ElementClassFacts<D, T, H, V>
where
    D: Fn(TypeId) -> bool,
    T: Fn(TypeId) -> bool,
    H: Fn(TypeId) -> bool,
    V: Fn(TypeId) -> bool,
{
    /// Apply the four answers to one class id.
    pub fn answers(&self, id: TypeId) -> ClassAnswers {
        ClassAnswers {
            has_dtor: (self.has_dtor)(id),
            is_trait: (self.is_trait)(id),
            is_heap_class: (self.is_heap_class)(id),
            is_struct_value: (self.is_struct_value)(id),
        }
    }
}

/// The four answers for one class id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassAnswers {
    /// The class owns a destructor.
    pub has_dtor: bool,
    /// The id names a trait.
    pub is_trait: bool,
    /// The id names a heap class rather than an inline type or a handle.
    pub is_heap_class: bool,
    /// The id names a struct, laid out in the slot that holds it.
    pub is_struct_value: bool,
}

impl HirType {
    /// `true` when this type is a value of an enum whose payload owns a
    /// resource ([`is_owning_enum`]): the type-level half of an enum teardown,
    /// which a destructor must exist for before any pass has proved the holder
    /// the payload's only one.
    pub fn is_owning_enum_in(&self, types: &[(TypeId, HirTypeDef)]) -> bool {
        matches!(self, HirType::User(held) if is_owning_enum(types, *held))
    }
}
