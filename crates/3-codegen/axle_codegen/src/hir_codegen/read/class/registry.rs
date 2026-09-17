//! The member registry — one lookup per question.
//!
//! `TypeIndices` is derived from the same `HirProgram` the rest of this folder
//! reads, and is subject to the same rule: a lowerer that opens the table and
//! branches inline is a lowerer deciding something. Each function here is *the*
//! lookup of its map, so the answer a site gets is the answer every other site
//! gets.
//!
//! Asking one question two ways is how the answers part. "What is this class's
//! base" has two maps that could answer it — `class_bases` and the
//! `HirTypeDef` — and they are not the same map: `class_bases` holds an entry
//! only for a def that reached `TypeIndices::compute` as a `Class` /
//! `Exception`. One reader is what keeps a lowerer from picking the other.

use axle_hir::{FunctionId, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// The destructor of `id`, or `None` when tearing an instance down runs none.
///
/// Nominated by `HirFunctionKind::Destructor { class }`, with a name-based
/// fallback for the stdlib's post-rewrite symbols — so a class whose `__dtor`
/// suffix was mangled away still resolves. **The only reader of the map**: an
/// instance released against a different answer than the one its allocation
/// was gated on is a mismatched free, and asking once is what makes the two
/// ends the same question rather than two that agree.
pub(in crate::hir_codegen) fn destructor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.indices.destructors.get(&id).copied()
}

/// The constructor `id` declares — *its own*, never an inherited one. A
/// subclass that declares none answers `None` here; walking the chain for the
/// nearest ancestor's is a separate question with a separate answer, and
/// `alloc/heap.rs` asks it by iterating this one over [`base`].
pub(in crate::hir_codegen) fn constructor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.indices.constructors.get(&id).copied()
}

/// The class `id` derives from — `None` for a root class, and equally `None`
/// for a `TypeId` that names no class at all.
///
/// The two absences are deliberately one answer: every consumer here walks
/// upward and stops, and a caller that distinguished them would be asking
/// whether a type is a class, which [`crate::hir_codegen::ProgramCodegen::type_def`]
/// answers directly.
pub(in crate::hir_codegen) fn base(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Option<TypeId> {
    cg.indices.class_bases.get(&id).copied().flatten()
}

/// Every class in the program, in ascending `TypeId` order.
///
/// Sorted rather than in map order: `decl_types` compares the tags of what
/// this returns pairwise, and reports a collision by naming a class — so a
/// `HashMap`'s run-to-run key order would make the same program blame a
/// different one of the pair. Sorting costs nothing and buys that.
pub(in crate::hir_codegen) fn all_classes(cg: &ProgramCodegen<'_, '_>) -> Vec<TypeId> {
    let mut out: Vec<TypeId> = cg.indices.class_bases.keys().copied().collect();
    out.sort_unstable();
    out
}
