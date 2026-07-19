//! Shared owned-graph classifiers for the escape passes.
//!
//! These answer the two questions both the owned-child stack promotion
//! ([`super::owned_stack`]) and the arena pass ([`super::arena`]) ask about
//! a class's owned heap fields and about which classes carry a destructor.
//! Kept apart from either pass so the two read the same facts and cannot
//! drift.

use axle_hir::{HirFunctionKind, HirProgram, HirType, HirTypeDef, TypeId};
use std::collections::HashSet;

/// A `HeapOwned<class>` field's class id (`None` for a POD / buffer /
/// shared / borrow field). Mirrors `arena::frame_util::is_heap_owned_object`.
pub(super) fn owned_heap_field_class(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::HeapOwned(inner) => inner.peel_class_id(),
        _ => None,
    }
}

/// Owned-heap field indices of a class / exception type-def, in layout
/// order. Empty for a non-aggregate.
pub(super) fn owned_heap_field_indices(types: &[(TypeId, HirTypeDef)], class: TypeId) -> Vec<u32> {
    let Some((_, def)) = types.get(class.0 as usize) else {
        return Vec::new();
    };
    let fields = match def {
        HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => fields,
        _ => return Vec::new(),
    };
    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| owned_heap_field_class(&f.ty).is_some())
        .map(|(i, _)| i as u32)
        .collect()
}

/// Set of class `TypeId`s declaring a destructor — user-written OR
/// synthesised (both are `HirFunctionKind::Destructor` functions). A class
/// in this set is a **non-leaf** owned graph: it must never be arena-promoted
/// (the reset skips per-object dtors) and never counts as a stack-promotable
/// leaf child (its own owned children would need their dtor to run).
pub(super) fn collect_destructor_classes(program: &HirProgram) -> HashSet<TypeId> {
    let mut s = HashSet::new();
    for f in &program.functions {
        if let HirFunctionKind::Destructor { class, .. } = f.kind {
            s.insert(class);
        }
    }
    s
}
