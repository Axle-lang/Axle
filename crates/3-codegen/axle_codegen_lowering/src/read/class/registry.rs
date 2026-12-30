//! The member registry, one lookup per question. `TypeIndices` derives from the
//! same `HirProgram` as the rest of this folder, and a lowerer that opens the
//! table and branches inline is deciding something. A class's base is the
//! hierarchy's question (`HirProgram::base_chain`); `class_bases` is read here
//! only for which classes exist.

use axle_hir_core::ids::{FunctionId, TypeId};

use super::hierarchy;
use crate::ProgramCodegen;

/// What tears down an object owned under the type `id`, subclasses included, or
/// `None` when it runs nothing (`DtorIndex::of_object`).
pub(crate) fn object_teardown(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Option<FunctionId> {
    cg.indices.destructors.of_object(id)
}

/// The destructor of an object of exactly `id`, or `None` when tearing one down
/// runs none.
///
/// Nominated by `HirFunctionKind::Destructor { class }`, with a name-based
/// fallback for the stdlib's rewritten symbols. A release that knows only the
/// type of the owner asks [`object_teardown`].
pub(crate) fn destructor(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Option<FunctionId> {
    cg.indices.destructors.of_exactly(id)
}

/// The constructor `id` declares when it declares exactly one, never an
/// inherited one. A subclass with none, or a class with several (the site's
/// `HirAllocation::ctor_fid` names the one to run), answers `None`.
fn constructor(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Option<FunctionId> {
    let ctors = cg.indices.constructors_of(id);
    (ctors.len() == 1).then(|| ctors[0])
}

/// The constructor an allocation of `class` runs: the one sema stamped on the
/// site, which is every site of an analysed program
/// (`hir_analyses::dispatch::site_constructor`).
///
/// An unstamped site is a hand-built one. It is answered by the rule the stamp
/// transcribes — the class's only constructor, else the nearest ancestor's —
/// from this one door, so the lowerers that allocate cannot each walk the
/// hierarchy their own way.
pub(crate) fn site_constructor(
    cg: &ProgramCodegen<'_, '_>,
    class: TypeId,
    stamped: Option<FunctionId>,
) -> Option<FunctionId> {
    stamped.or_else(|| hierarchy::base_chain(cg, class).find_map(|level| constructor(cg, level)))
}

/// Every class in the program, in ascending `TypeId` order. Sorted because
/// `decl_types` compares tags pairwise and names a class in a collision, and a
/// `HashMap`'s order would make one program blame a different one of the pair.
pub(crate) fn all_classes(cg: &ProgramCodegen<'_, '_>) -> Vec<TypeId> {
    let mut out: Vec<TypeId> = cg.indices.class_bases.keys().copied().collect();
    out.sort_unstable();
    out
}
