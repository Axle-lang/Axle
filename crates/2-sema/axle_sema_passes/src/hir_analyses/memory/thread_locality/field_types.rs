//! Field and payload type enumeration shared by the seeding closure and the
//! stamping universe.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirField, HirTypeDef};

/// One field of a type definition, as the thread-locality walks read it.
pub(in crate::hir_analyses) struct FieldType<'a> {
    /// The field's name; for an enum payload, the variant that carries it.
    pub(in crate::hir_analyses) name: &'a str,
    /// The field's declared type.
    pub(in crate::hir_analyses) ty: &'a HirType,
}

/// Every field declared directly on `def` — struct/class/exception fields, or
/// the flattened payload types of every enum variant. Empty for a trait or
/// alias (neither carries a field/payload shape). Shared by
/// [`seed::close_over_field_graph`] (walks only reachable classes, and names
/// the field that closed a class over) and [`stamp::collect_universe`] (walks
/// every class unconditionally).
pub(in crate::hir_analyses) fn type_fields(def: &HirTypeDef) -> Vec<FieldType<'_>> {
    match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields
            .iter()
            .map(|f: &HirField| FieldType {
                name: &f.name,
                ty: &f.ty,
            })
            .collect(),
        HirTypeDef::Enum { variants, .. } => variants
            .iter()
            .flat_map(|v| v.fields.iter().map(|ty| FieldType { name: &v.name, ty }))
            .collect(),
        HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => Vec::new(),
    }
}

/// The type of every field [`type_fields`] lists.
pub(in crate::hir_analyses) fn type_field_types(def: &HirTypeDef) -> Vec<&HirType> {
    type_fields(def).into_iter().map(|f| f.ty).collect()
}

/// Collect into `out` every class id nested anywhere in `ty`, the relation the
/// thread-locality taint follows: through every wrapper, and through the composites that
/// hold instances ([`HirType::held_types`]).
///
/// A class missed here, a `Shared<D>` hidden in a tuple or in a `Future`, is promoted to
/// the non-atomic count while two threads share it: a torn count, then a double free.
/// Collecting one too many only forgoes the optimisation.
pub(in crate::hir_analyses) fn collect_nested_class_ids(ty: &HirType, out: &mut Vec<TypeId>) {
    if let HirType::User(id) | HirType::TraitObject { trait_id: id, .. } = ty {
        out.push(*id);
    }
    for held in ty.held_types() {
        collect_nested_class_ids(held, out);
    }
}

/// Collect into `out` every class id that sits under a `Shared` or a `Weak` anywhere in
/// `ty`: the classes whose block is co-owned along `ty`, which keep the atomic count when
/// `ty` escapes. Misses and extras cost what they do in [`collect_nested_class_ids`].
pub(in crate::hir_analyses) fn collect_shared_weak_class_ids(ty: &HirType, out: &mut Vec<TypeId>) {
    if let HirType::HeapShared(inner) | HirType::HeapWeak(inner) = ty {
        collect_nested_class_ids(inner, out);
    }
    for held in ty.held_types() {
        collect_shared_weak_class_ids(held, out);
    }
}
