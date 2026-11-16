//! Where a class's fields sit, and what a load of one reads.
//!
//! Every question here is answered from the type definition and the layout side
//! tables sema stamped on it, so each map has exactly one reader, in this file.

use axle_hir::{HirType, LayoutRepr, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// The permutation sema assigned `id`'s fields, in declaration order, or
/// `None` when the type is laid out as written.
///
/// **The only reader of the map**, hence the only place the table's
/// applicability is decided: two readers with two admissibility rules would apply
/// a layout to the struct body and not to an access (or the reverse) and place
/// two fields on one slot silently. The length agreement with the type's field
/// list is checked here, once.
///
/// An absent or inapplicable entry *is* the identity permutation, so a type sema
/// declined lays out exactly as declared.
pub(in crate::hir_codegen) fn field_slots<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir [u32]> {
    let slots = cg.hir.field_slots.get(&id)?;
    (slots.len() == field_count(cg, id)).then_some(slots.as_slice())
}

/// The layout `id` declared, if any.
///
/// Absent for an ordinary type, whose arrangement is the compiler's
/// ([`field_slots`]). Present means the arrangement is a promise to something
/// outside the program, and the only thing codegen does differently is the
/// packed flag on the struct body, which LLVM takes as a property of the type.
pub(in crate::hir_codegen) fn layout_repr(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<LayoutRepr> {
    cg.hir.layout_repr.get(&id).copied()
}

/// The physical slot a field of `id` occupies, given its declaration index.
///
/// Derived from [`field_slots`], so a table not applied wholesale is not applied
/// piecewise.
pub(in crate::hir_codegen) fn field_slot(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
    logical: u32,
) -> u32 {
    field_slots(cg, id)
        .and_then(|slots| slots.get(logical as usize).copied())
        .unwrap_or(logical)
}

/// The class stored **inside** `host` at declaration index `logical`, or `None`
/// when that field holds a pointer like every other one.
///
/// **The only reader of `inline_fields`**, as [`field_slots`] is of its map:
/// layout and addressing must consume one answer, or a field laid out inline gets
/// addressed as a pointer, loading an object's first eight bytes with no
/// diagnostic. Both the sema decision and its needed shape are checked here: a
/// chosen field whose type is not `HeapOwned<User>` answers `None`.
pub(in crate::hir_codegen) fn inlined_child(
    cg: &ProgramCodegen<'_, '_>,
    host: TypeId,
    logical: u32,
) -> Option<TypeId> {
    if !cg
        .hir
        .inline_fields
        .get(&host)
        .is_some_and(|set| set.contains(&logical))
    {
        return None;
    }
    match &cg
        .type_def(host)?
        .declared_fields()
        .get(logical as usize)?
        .ty
    {
        HirType::HeapOwned(inner) => match inner.as_ref() {
            HirType::User(child) => Some(*child),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `host` stores any child inline, i.e. whether its body must be
/// emitted after its children's.
pub(in crate::hir_codegen) fn has_inlined_children(
    cg: &ProgramCodegen<'_, '_>,
    host: TypeId,
) -> bool {
    (0..field_count(cg, host) as u32).any(|i| inlined_child(cg, host, i).is_some())
}

/// The type field `logical` of `id` is **declared** at, which a load of it reads.
/// Not recoverable from the reading expression: `x?.f` is `T | null` whether `f`
/// was declared `T` or `T | null`, and guessing loads an `i8` out of an
/// `{ i1, i8 }` slot for the second.
pub(in crate::hir_codegen) fn field_type<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
    logical: u32,
) -> Option<&'hir HirType> {
    cg.type_def(id)?
        .declared_fields()
        .get(logical as usize)
        .map(|f| &f.ty)
}

/// How many stored fields `id` declares, the length any permutation of them must
/// have; zero for a definition that stores none, which is never permuted.
///
/// `declared_fields` already classifies the definition, so matching variants to
/// reach `.len()` would re-spell it. The definition comes from
/// [`ProgramCodegen::type_def`], a `get` by `TypeId.0`: a `find` would read "no
/// such type" as "no fields".
pub(in crate::hir_codegen) fn field_count(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> usize {
    cg.type_def(id).map_or(0, |def| def.declared_fields().len())
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
