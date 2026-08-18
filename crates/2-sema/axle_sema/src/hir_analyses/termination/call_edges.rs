//! Resolution of the implicit call edges the termination walk must gate
//! on — the ctor a `new Foo()` / `Constructor` runs and the dtor a
//! compiler-inserted teardown runs — into `FunctionId`s the whole-program
//! fixpoint can prove.
//!
//! Entry: the whole [`HirProgram`] (for the one-shot class → ctor/dtor
//! indices) or one payload type (for an enum's owning-object fields). Exit:
//! `FunctionId` / `TypeId` lookups; no walker state and no side effects, so
//! these stay pure helpers the [`super::TerminationWalker`] consults.

use std::collections::HashMap;

use axle_hir::naming::{ctor_of, dtor_of};
use axle_hir::{FunctionId, HirProgram, HirType, HirTypeDef, TypeId};

/// Class `TypeId` → its constructor / destructor `FunctionId`, built in
/// one scan of `functions` (a name index) then one of `types`. The ctor
/// half mirrors `super::super::call_graph::build_ctor_lookup`; the dtor
/// half mirrors codegen's `indices.destructors`. A `new Foo()` allocation
/// edge and a compiler-inserted `<class>::__dtor` edge each resolve in
/// O(1) against these, so the whole-program walk stays linear.
pub(super) fn build_ctor_dtor_lookups(
    program: &HirProgram,
) -> (HashMap<TypeId, FunctionId>, HashMap<TypeId, FunctionId>) {
    let fn_by_name: HashMap<&str, FunctionId> = program
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.id))
        .collect();
    let mut ctors = HashMap::new();
    let mut dtors = HashMap::new();
    for (class_id, def) in program.types.iter() {
        // Only classes / exceptions carry a synthesised ctor/dtor keyed by
        // `ctor_of` / `dtor_of`; every other type def has neither.
        let name = match def {
            HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => name.as_str(),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => continue,
        };
        if let Some(&fid) = fn_by_name.get(ctor_of(name).as_str()) {
            ctors.insert(*class_id, fid);
        }
        if let Some(&fid) = fn_by_name.get(dtor_of(name).as_str()) {
            dtors.insert(*class_id, fid);
        }
    }
    (ctors, dtors)
}

/// The owning-object class of an enum payload field, if any: an owned
/// `HeapOwned<User>` field whose scope-exit teardown runs the class's
/// `__dtor`. Mirrors codegen's `EnumPayloadDrop::Object` arm in
/// `stmt::drop_enum`, which routes to `emit_dtor_then_free`.
pub(super) fn owning_object_class(ty: &HirType) -> Option<TypeId> {
    if let HirType::HeapOwned(inner) = ty {
        if let HirType::User(id) = inner.as_ref() {
            return Some(*id);
        }
    }
    None
}
