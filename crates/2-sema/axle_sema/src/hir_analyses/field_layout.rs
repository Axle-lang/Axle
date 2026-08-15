//! Field layout — the physical slot each field occupies, packed by alignment.
//!
//! Entry: a whole [`HirProgram`] after the type table is final. Exit:
//! [`HirProgram::field_slots`], read by codegen's `phys_field_index` — the one
//! translation point between a source field index and an LLVM struct slot.
//!
//! # Why it exists
//!
//! LLVM lays a struct out in the order it is handed the field types, inserting
//! whatever padding each one's alignment demands. Declaration order is a
//! statement about how the author reads the type, not about how it should sit
//! in memory, and the two disagree often:
//!
//! ```text
//! struct M { a : i8; b : i64; c : i8; }
//!   as declared   { i8, i64, i8 }   24 bytes, 14 of them padding
//!   as packed     { i64, i8, i8 }   16 bytes, 6 of them padding
//! ```
//!
//! Sorting by descending alignment is the classic answer and it is the whole
//! algorithm: every field then sits at an offset its own alignment already
//! satisfies, so padding appears only once, at the end. A third off `M` is a
//! third more of them per cache line, which is the point — this is an L2/L3
//! lever, not an instruction-count one.
//!
//! # The rank is a heuristic, and its failure mode is benign
//!
//! [`align_rank`] is a coarse, target-independent proxy for alignment, not the
//! ABI's answer — that belongs to `AbiLayout`, on the other side of the
//! pipeline. It does not need to be exact: codegen emits whatever order the
//! slots say, and *every* access maps through the same table, so a mis-ranked
//! field produces a layout that is merely less dense. There is no ranking that
//! makes a program wrong, only one that makes it fatter. That asymmetry is what
//! lets sema decide this without owning the target's ABI.
//!
//! # What is left alone, and why each one is not optional
//!
//! * **Anything in a stdlib build, and every stdlib type in a user build.**
//!   Their ctor/method bodies are compiled once into the embedded `stdlib.bc`
//!   with a frozen layout; a per-program permutation on this side would read
//!   fields at offsets the baked bodies never wrote. Same reasoning, same
//!   exclusion, as [`super::rtti_layout`].
//! * **Throwable classes.** Their layout is the runtime's `ExceptionPayload
//!   { message@0, type_id@8 }` ABI, which names slots by position.
//! * **Types of fewer than two fields.** Nothing to permute, and an entry for
//!   them would say "permuted" where nothing was.
//!
//! Everything excluded is simply absent from the table, where absent means the
//! identity permutation — so an exclusion costs density and can cost nothing
//! else.
//!
//! # Declaration order still exists, and still matters
//!
//! The slot is a *layout* fact. Field **indices** are unchanged: sema keeps
//! stamping `HirFieldExpr.index` in declaration order, the synthesised
//! destructor still releases fields in reverse declaration order, and the
//! stdlib metadata still exports them as written. Only codegen's final
//! addressing consults the permutation.

use axle_hir::{HirField, HirProgram, HirType, HirTypeDef, TypeId};

/// Fill [`HirProgram::field_slots`] for every type worth packing. Idempotent: a
/// rerun over an unchanged type table produces the same permutations.
pub(crate) fn run(program: &mut HirProgram) {
    program.field_slots.clear();
    // The stdlib self-build bakes every layout it produces into `stdlib.bc`;
    // a user unit must reproduce those offsets exactly, and the cheapest way
    // to guarantee that is for neither side to permute them.
    if program.is_stdlib_build {
        return;
    }
    let frames = async_frames(program);
    let permuted: Vec<(TypeId, Vec<u32>)> = program
        .types
        .iter()
        .filter(|(id, def)| permutable(program, *id, def) && !frames.contains(id))
        .filter_map(|(id, def)| slots_for(fields_of(def)?).map(|slots| (*id, slots)))
        .collect();
    program.field_slots.extend(permuted);
}

/// Every `async fn`'s state-machine frame type.
///
/// A frame is a class in the type table like any other and is the one kind that
/// must not move: its layout is an ABI shared with the coroutine runtime, which
/// drives a suspended frame through a `i64 (ptr)` resume entry and reads the
/// state word at a position neither side re-derives. Permuting it is a
/// miscompile that no type error catches — every async sample in the corpus
/// fails at once, which is how this exclusion was found.
fn async_frames(program: &HirProgram) -> std::collections::HashSet<TypeId> {
    program
        .functions
        .iter()
        .filter_map(|f| f.async_frame)
        .collect()
}

/// Whether this type's fields may be reordered at all.
fn permutable(program: &HirProgram, id: TypeId, def: &HirTypeDef) -> bool {
    if program.stdlib_classes.contains(&id) || program.class_is_throwable(id) {
        return false;
    }
    matches!(def, HirTypeDef::Struct { .. } | HirTypeDef::Class { .. })
}

/// The stored fields of a type, or `None` for a definition that has none to
/// lay out (an enum's payload union and a trait's absent body are laid out
/// elsewhere, by rules this permutation would have nothing to say about).
fn fields_of(def: &HirTypeDef) -> Option<&[HirField]> {
    match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => Some(fields),
        HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } | HirTypeDef::Trait { .. } => None,
    }
}

/// The permutation for `fields`, or `None` when it is the identity — an entry
/// that changes nothing is noise in a table whose whole meaning is "this type
/// is not laid out as written".
fn slots_for(fields: &[HirField]) -> Option<Vec<u32>> {
    if fields.len() < 2 {
        return None;
    }
    // Descending alignment, declaration order breaking every tie. The tie-break
    // is what makes the result reproducible: two fields of the same rank must
    // land in a fixed order, or the layout would depend on the sort's internals
    // and a rebuilt compiler could disagree with a baked one.
    let mut order: Vec<usize> = (0..fields.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(align_rank(&fields[i].ty)));
    let mut slots = vec![0u32; fields.len()];
    for (slot, &logical) in order.iter().enumerate() {
        slots[logical] = slot as u32;
    }
    (slots.iter().enumerate().any(|(i, &s)| i as u32 != s)).then_some(slots)
}

/// A coarse alignment rank in bytes: what LLVM will want this field aligned to.
///
/// Every pointer-shaped type ranks 8 because that is what it lowers to,
/// whatever it points at. A wildcard rather than an exhaustive match, and
/// deliberately: a variant this does not name is ranked pointer-sized, which
/// places it among the most-aligned and can only cost density. Exhaustiveness
/// earns its keep where a missed variant is a missed *decision*; here it would
/// only be a missed byte.
fn align_rank(ty: &HirType) -> u8 {
    match ty {
        HirType::I8 | HirType::Bool => 1,
        HirType::I16 => 2,
        HirType::I32 | HirType::F32 | HirType::Char => 4,
        // A statically-sized inline array is aligned to its element, not to a
        // pointer: `i8[16]` is a 16-byte field wanting 1-byte alignment, and
        // ranking it 8 would push a genuinely 8-aligned neighbour behind it.
        HirType::Array { elem, size } if !matches!(size, axle_hir::ArraySize::Dynamic) => {
            align_rank(elem)
        }
        _ => 8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::Visibility;

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.to_string(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    /// The case the whole pass exists for: the widest field moves to the front,
    /// and the two narrow ones keep their order behind it.
    #[test]
    fn test_slots_for_packs_widest_first() {
        let fields = [
            field("a", HirType::I8),
            field("b", HirType::I64),
            field("c", HirType::I8),
        ];
        // `b` (logical 1) takes slot 0; `a` and `c` follow in declaration order.
        assert_eq!(slots_for(&fields), Some(vec![1, 0, 2]));
    }

    /// A type already in descending order is not recorded: an entry that
    /// permutes nothing would claim a decision the pass did not take.
    #[test]
    fn test_slots_for_declines_an_already_packed_type() {
        let fields = [field("a", HirType::I64), field("b", HirType::I8)];
        assert_eq!(slots_for(&fields), None);
    }

    /// Equal ranks never reorder. Reproducibility rests on this: a layout that
    /// depended on the sort's tie-breaking could differ between a baked build
    /// and the one reading it.
    #[test]
    fn test_slots_for_is_stable_within_a_rank() {
        let fields = [
            field("a", HirType::I32),
            field("b", HirType::I32),
            field("c", HirType::I32),
        ];
        assert_eq!(slots_for(&fields), None);
    }

    /// A single field has no permutation to record.
    #[test]
    fn test_slots_for_declines_a_lone_field() {
        assert_eq!(slots_for(&[field("only", HirType::I8)]), None);
    }

    /// An inline array ranks by its element, not as a pointer — otherwise a
    /// 16-byte `i8[16]` would displace a field that genuinely needs 8-byte
    /// alignment and the packing would lose to the order it replaced.
    #[test]
    fn test_align_rank_reads_an_inline_array_through_its_element() {
        let inline = HirType::Array {
            elem: Box::new(HirType::I8),
            size: axle_hir::ArraySize::Static(16),
        };
        assert_eq!(align_rank(&inline), 1);
        let dynamic = HirType::Array {
            elem: Box::new(HirType::I8),
            size: axle_hir::ArraySize::Dynamic,
        };
        assert_eq!(align_rank(&dynamic), 8, "a dynamic array is a pointer");
    }

    /// Pointer-shaped and unnamed types rank widest, which is the direction
    /// that costs density rather than correctness.
    #[test]
    fn test_align_rank_treats_every_reference_as_pointer_wide() {
        assert_eq!(align_rank(&HirType::String), 8);
        assert_eq!(align_rank(&HirType::I64), 8);
        assert_eq!(align_rank(&HirType::F64), 8);
        assert_eq!(
            align_rank(&HirType::HeapOwned(Box::new(HirType::I8))),
            8,
            "a pointer to a byte is still a pointer"
        );
    }
}
