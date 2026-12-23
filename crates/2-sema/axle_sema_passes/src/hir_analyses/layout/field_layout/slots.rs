//! The field-layout pass body: which types are permutable, and the slot
//! permutation the solver returns for each.

use std::collections::HashSet;

use axle_common::layout;
use axle_common::layout::{FieldShape, LayoutPolicy};
use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirField, HirProgram, HirTypeDef};

/// Fill [`HirProgram::field_slots`] for every type worth packing.
/// Idempotent: a rerun over an unchanged type table produces the same
/// permutations.
pub(crate) fn run(program: &mut HirProgram) {
    program.field_slots.clear();

    // The stdlib self-build bakes every layout it produces into `stdlib.bc`;
    // a user unit must reproduce those offsets exactly, and the cheapest way
    // to guarantee that is for neither side to permute them.
    if program.is_stdlib_build {
        return;
    }
    let frames = machine_frames(program);
    let inherited = inheritance_chains(program);
    let permuted: Vec<(TypeId, Vec<u32>)> = program
        .types
        .iter()
        .filter(|(id, def)| {
            permutable(program, *id, def) && !frames.contains(id) && !inherited.contains(id)
        })
        .filter_map(|(id, def)| slots_for(program, *id, fields_of(def)?).map(|slots| (*id, slots)))
        .collect();
    program.field_slots.extend(permuted);
}

/// Every machine's state-machine frame type.
///
/// A frame is a class in the type table like any other and is the one kind that
/// must not move: its layout is an ABI shared with the coroutine runtime, which
/// drives a suspended frame through a `i64 (ptr)` resume entry and reads the
/// state word at a position neither side re-derives. Permuting it is a
/// miscompile that no type error catches — every machine sample in the corpus
/// fails at once, which is how this exclusion was found.
pub(super) fn machine_frames(program: &HirProgram) -> HashSet<TypeId> {
    program
        .functions
        .iter()
        .filter_map(|f| f.machine_frame())
        .collect()
}

/// Every class that stands in an inheritance chain — one that has a base,
/// and one that *is* a base.
///
/// A base's methods address its fields through the base's own arrangement
/// and are called with a derived instance. Permuting the two types
/// independently puts one field at two offsets, and the write lands at
/// whichever the *callee* was compiled against: a base method sets a flag
/// the derived class then reads from a different slot, and reads garbage
/// from its own. Nothing goes red — the write happens, to the wrong
/// bytes.
///
/// The exclusion is both ends of every edge, not just the derived one: a
/// base permuted alone moves the very fields the derived is obliged to
/// keep in place.
///
/// Conservative in the direction of **correctness against density**. A
/// class in a hierarchy is laid out as declared, which costs padding and
/// nothing else; the alternative costs a silent miscompile. Recovering
/// the density means permuting the derived's *own* fields while pinning
/// the inherited prefix to the base's arrangement — a bigger change than
/// the one that stops the bug.
pub(super) fn inheritance_chains(program: &HirProgram) -> HashSet<TypeId> {
    let mut chained = HashSet::new();
    for (id, def) in program.types.iter() {
        if let HirTypeDef::Class {
            base: Some(parent), ..
        } = def
        {
            chained.insert(*id);
            chained.insert(*parent);
        }
    }
    chained
}

/// Whether this type's fields may be reordered at all.
pub(super) fn permutable(program: &HirProgram, id: TypeId, def: &HirTypeDef) -> bool {
    if program.stdlib_classes.contains(&id)
        || program.class_is_throwable(id)
        // The author declared the arrangement. Every other exclusion here is a
        // layout the *compiler* knows is frozen; this is the one it cannot know
        // without being told.
        || program.layout_repr.contains_key(&id)
    {
        return false;
    }
    matches!(def, HirTypeDef::Struct { .. } | HirTypeDef::Class { .. })
}

/// The stored fields of a type, or `None` for a definition that has none to
/// lay out (an enum's payload union and a trait's absent body are laid out
/// elsewhere, by rules this permutation would have nothing to say about).
pub(super) fn fields_of(def: &HirTypeDef) -> Option<&[HirField]> {
    match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => Some(fields),
        HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } | HirTypeDef::Trait { .. } => None,
    }
}

/// A type with fewer fields has no order to improve.
pub(super) const MIN_FIELDS_TO_PERMUTE: usize = 2;

/// The permutation for `fields`, or `None` when it is the identity — an entry
/// that changes nothing is noise in a table whose whole meaning is "this type
/// is not laid out as written".
///
/// The shapes handed to the solver carry the rank in **both** positions. The
/// rank is an alignment, so that half is right; the size half is a stand-in,
/// and it is sound only because this call reads `slots` and nothing else. The
/// solver also returns offsets and a total, and **neither may be read from
/// here** — they would come from a stand-in size. The bytes a
/// program can see come from the target, at the codegen boundary.
pub(super) fn slots_for(
    program: &HirProgram,
    host: TypeId,
    fields: &[HirField],
) -> Option<Vec<u32>> {
    if fields.len() < MIN_FIELDS_TO_PERMUTE {
        return None;
    }
    let shapes: Vec<FieldShape> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let r = u64::from(super::rank::field_rank(program, host, i as u32, &f.ty));
            FieldShape::new(r, r)
        })
        .collect();
    let solved = layout::solve(None, &shapes, LayoutPolicy::PackByAlign);
    (!solved.is_identity_order()).then_some(solved.slots)
}
