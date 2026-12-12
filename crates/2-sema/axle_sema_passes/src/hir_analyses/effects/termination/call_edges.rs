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

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::dtor_of;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirProgram, HirTypeDef};

/// Class `TypeId` → the destructor a compiler-inserted teardown runs.
///
/// Constructors are **not** here: they are
/// [`axle_sema_facts::call::resolve::CtorIndex`], the one copy every
/// interprocedural pass resolves against. This is the dtor half only, and it
/// stays local because no other pass asks which destructor a teardown runs —
/// a lookup with one consumer is not a shared fact.
///
/// A compiler-inserted `<class>::__dtor` edge resolves in O(1) against it, so
/// the whole-program walk stays linear.
pub(super) fn build_dtor_lookup(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    let fn_by_name: HashMap<&str, FunctionId> = program
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.id))
        .collect();
    let mut dtors = HashMap::new();
    for (class_id, def) in program.types.iter() {
        // Only classes / exceptions carry a synthesised dtor keyed by
        // `dtor_of`; every other type def has none.
        let name = match def {
            HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => name.as_str(),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => continue,
        };
        if let Some(&fid) = fn_by_name.get(dtor_of(name).as_str()) {
            dtors.insert(*class_id, fid);
        }
    }
    dtors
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
