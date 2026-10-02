//! Where a class's fields sit, and what a load of one reads.
//!
//! Every question here is answered from the type definition and the layout
//! side tables sema stamped on it — never from a second computation, which is
//! why each map has exactly one reader and it is in this file.

use axle_hir::{HirType, LayoutRepr, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// The permutation sema assigned `id`'s fields, in declaration order, or
/// `None` when the type is laid out as written.
///
/// **The only reader of the map**, and therefore the only place the table's
/// applicability is decided. Two readers with two admissibility rules is how a
/// layout gets applied to the struct body and not to an access, or the reverse:
/// each would be locally reasonable and together they would place two fields on
/// one slot, silently. So the length agreement with the type's own field list
/// is checked here, once, and every consumer inherits the same answer.
///
/// An absent — or inapplicable — entry *is* the identity permutation, which is
/// what makes a type sema declined, or a program compiled before the analysis
/// existed, lay out exactly as declared.
pub(in crate::hir_codegen) fn field_slots<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir [u32]> {
    let slots = cg.hir.field_slots.get(&id)?;
    (slots.len() == field_count(cg, id)).then_some(slots.as_slice())
}

/// The layout `id` declared, if it declared one.
///
/// Absent is the answer for every ordinary type: the compiler arranged it, and
/// codegen emits whatever arrangement `field_slots` reports. Present means the
/// arrangement is a promise to something outside the program, and the one thing
/// codegen has to do differently about it is the packed flag on the struct body
/// — LLVM takes that as a property of the type rather than as an arrangement it
/// can be handed.
pub(in crate::hir_codegen) fn layout_repr(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<LayoutRepr> {
    cg.hir.layout_repr.get(&id).copied()
}

/// The physical slot a field of `id` occupies, given its declaration index.
///
/// Derived from [`field_slots`] rather than from the map, so a table this
/// codegen would not apply wholesale is not applied piecewise either.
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
/// **The only reader of `inline_fields`**, for the reason [`field_slots`] is
/// the only reader of its map: the layout of the struct body and the addressing
/// of one of its fields are two consumers of one answer, and two consumers that
/// each decide applicability is how a field ends up laid out inline and
/// addressed as a pointer — a load of the first eight bytes of an object, with
/// no crash and no diagnostic.
///
/// So both the sema decision *and* the shape it needs are checked here, once. A
/// field sema chose whose type is not `HeapOwned<User>` answers `None`: the set
/// says which fields, the type says what they are, and inlining needs both to
/// agree.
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

/// Whether `host` stores any child inline — the question the type declaration
/// asks to know whether its body must be emitted after its children's.
pub(in crate::hir_codegen) fn has_inlined_children(
    cg: &ProgramCodegen<'_, '_>,
    host: TypeId,
) -> bool {
    (0..field_count(cg, host) as u32).any(|i| inlined_child(cg, host, i).is_some())
}

/// The type field `logical` of `id` is **declared** at — the type a load of it
/// reads.
///
/// Not recoverable from the reading expression's own type once `?.` has wrapped
/// it. `x?.f` has type `T | null` whether `f` was declared `T` or already
/// `T | null`, because the two collapse into one type; peeling the result to
/// guess which was written loads an `i8` out of an `{ i1, i8 }` slot for the
/// second. The declaration is the only reading that tells them apart, so the
/// lowerer asks it rather than inferring from the shape it was handed.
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

/// How many stored fields `id` declares — the one door for the question, and
/// the length any permutation of them must have. Zero for a definition that
/// stores none, which is also the length no permutation can match, so such a
/// type is never permuted.
///
/// The count is `declared_fields`, which already classifies the definition
/// (struct / class / exception carry a list, trait / enum / alias an empty
/// one); a second site matching the variants to reach `.len()` re-spells that
/// classification and drifts from it the moment a variant joins either side.
/// And the definition is reached through [`ProgramCodegen::type_def`], the
/// `get` on the id-keyed table: sema mints `TypeId.0` as the table's own
/// position (`HirProgram::push_type`), so a `find` over it answers a question
/// about the table's order that no caller asks, and its `None` reads like
/// "no fields" where the truth would be "no such type".
pub(in crate::hir_codegen) fn field_count(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> usize {
    cg.type_def(id).map_or(0, |def| def.declared_fields().len())
}
