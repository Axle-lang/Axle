//! The member registry — one lookup per question.
//!
//! `TypeIndices` is derived from the same `HirProgram` the rest of this folder
//! reads, and is subject to the same rule: a lowerer that opens the table and
//! branches inline is a lowerer deciding something. Each function here is *the*
//! lookup of its map, so the answer a site gets is the answer every other site
//! gets.
//!
//! Asking one question two ways is how the answers part. "What is this class's
//! base" is the hierarchy's own question, answered by `HirProgram::base_chain`;
//! `class_bases` is read here for the one thing it holds that the walk does not
//! — which classes exist at all.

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

/// The constructor `id` declares when it declares exactly one — *its own*,
/// never an inherited one. A subclass that declares none, or a class that
/// declares several, answers `None` here: an overloaded class has no single
/// class-level constructor, and the one a site runs is read off the allocation
/// node (`HirAllocation::ctor_fid`) instead. `alloc/heap.rs` asks for an
/// ancestor's by walking `HirProgram::base_chain` over this one.
pub(in crate::hir_codegen) fn constructor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    let ctors = cg.indices.constructors_of(id);
    (ctors.len() == 1).then(|| ctors[0])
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
