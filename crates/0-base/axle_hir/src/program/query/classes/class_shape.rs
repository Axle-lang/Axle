//! What kind of definition a type id names, asked of the type table.
//!
//! `HirType::User(id)` spells a class, a struct, an enum, an exception and a
//! trait alike, and only the table says which. The free functions take the
//! table and the handle set, because the passes that ask hold them apart from
//! the program; a caller holding the program asks it instead.
//!
//! Entry: a dense table, indexed by `TypeId`. Exit: an id the table does not
//! hold answers `false`.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use crate::program::{HirProgram, HirTypeDef};

/// `true` when `id` names a heap class: a `Class` definition whose instance
/// lives behind a pointer, not an inline struct/enum and not a stdlib handle
/// (whose value is a box address).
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
/// resource ([`axle_hir_core::ty::HirType::enum_payload_owns_resource`]) — the enums whose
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

impl HirProgram {
    /// `true` when `ty` is a value of an enum whose payload owns a resource
    /// ([`is_owning_enum`]): the type-level half of an enum teardown, which a
    /// destructor must exist for before any pass has proved the holder the
    /// payload's only one.
    pub fn holds_owning_enum(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(held) if is_owning_enum(&self.types, *held))
    }
}
