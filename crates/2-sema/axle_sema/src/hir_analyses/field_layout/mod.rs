//! Field layout — the physical slot each field occupies.
//!
//! Entry: a whole [`HirProgram`] after the type table is final. Exit:
//! [`HirProgram::field_slots`], read by codegen's `phys_field_index` —
//! the one translation point between a source field index and an LLVM
//! struct slot.
//!
//! This module is the **policy**: which types are packed and which are
//! left as declared. The arithmetic — order the fields, round each offset
//! up, round the total up — is [`axle_common::layout::solve`], which
//! knows nothing about Axle.
//!
//! # What this pass does **not** answer
//!
//! How big a record is, and where each field sits in bytes. Those come
//! from the target's own datalayout at the codegen boundary
//! (`AbiLayout`), because the target is what ultimately lays the struct
//! out — a second computation of the same number on this side would be a
//! table to keep in step, not a fact. What this pass decides is the
//! *arrangement*; what `layout_repr` decides is whether the arrangement is
//! the compiler's to choose. The bytes follow from both, once.
//!
//! The table stores **the identity by omission**. A type this pass did not
//! touch is laid out exactly as declared, which is what makes an excluded
//! type, a skipped pass, or a disabled feature cost density and nothing
//! else.
//!
//! # Why it exists
//!
//! LLVM lays a struct out in the order it is handed the field types,
//! inserting whatever padding each one's alignment demands. Declaration
//! order is a statement about how the author reads the type, not about how
//! it should sit in memory, and the two disagree often:
//!
//! ```text
//! struct M { a : i8; b : i64; c : i8; }
//!   as declared   { i8, i64, i8 }   24 bytes, 14 of them padding
//!   as packed     { i64, i8, i8 }   16 bytes, 6 of them padding
//! ```
//!
//! A third off `M` is a third more of them per cache line, which is the
//! point — this is an L2/L3 lever, not an instruction-count one.
//!
//! # What is left alone, and why each one is not optional
//!
//! * **Anything in a stdlib build, and every stdlib type in a user build.**
//!   Their ctor/method bodies are compiled once into the embedded
//!   `stdlib.bc` with a frozen layout; a per-program permutation on this
//!   side would read fields at offsets the baked bodies never wrote.
//! * **Throwable classes.** Their layout is the runtime's
//!   `ExceptionPayload { message@0, type_id@8 }` ABI, which names slots by
//!   position.
//! * **`async fn` frames.** A frame is an ABI shared with the coroutine
//!   runtime, which drives a suspended frame through a `i64 (ptr)` resume
//!   entry and reads the state word at a position neither side re-derives.
//! * **Records that declared a layout.** The arrangement is not the
//!   compiler's to choose: the marker says the fields sit where they were
//!   written, and codegen emits them in that order.
//!
//! # Declaration order still exists, and still matters
//!
//! The slot is a *layout* fact. Field **indices** are unchanged: sema keeps
//! stamping `HirFieldExpr.index` in declaration order, the synthesised
//! destructor still releases fields in reverse declaration order, and the
//! stdlib metadata still exports them as written. Only codegen's final
//! addressing consults the permutation.

mod rank;

use std::collections::HashSet;

use axle_hir::{layout_solve, FieldShape, HirField, HirProgram, HirTypeDef, LayoutPolicy, TypeId};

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
    let frames = async_frames(program);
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

/// Every `async fn`'s state-machine frame type.
///
/// A frame is a class in the type table like any other and is the one kind that
/// must not move: its layout is an ABI shared with the coroutine runtime, which
/// drives a suspended frame through a `i64 (ptr)` resume entry and reads the
/// state word at a position neither side re-derives. Permuting it is a
/// miscompile that no type error catches — every async sample in the corpus
/// fails at once, which is how this exclusion was found.
fn async_frames(program: &HirProgram) -> HashSet<TypeId> {
    program
        .functions
        .iter()
        .filter_map(|f| f.async_frame)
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
fn inheritance_chains(program: &HirProgram) -> HashSet<TypeId> {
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
fn permutable(program: &HirProgram, id: TypeId, def: &HirTypeDef) -> bool {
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
///
/// The shapes handed to the solver carry the rank in **both** positions. The
/// rank is an alignment, so that half is right; the size half is a stand-in,
/// and it is sound only because this call reads `slots` and nothing else. The
/// solver also returns offsets and a total, and **neither may be read from
/// here** — they would be computed from a size nobody measured. The bytes a
/// program can see come from the target, at the codegen boundary.
fn slots_for(program: &HirProgram, host: TypeId, fields: &[HirField]) -> Option<Vec<u32>> {
    if fields.len() < 2 {
        return None;
    }
    let shapes: Vec<FieldShape> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let r = u64::from(rank::field_rank(program, host, i as u32, &f.ty));
            FieldShape::new(r, r)
        })
        .collect();
    let solved = layout_solve(None, &shapes, LayoutPolicy::PackByAlign);
    (!solved.is_identity_order()).then_some(solved.slots)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirType, LayoutRepr, Visibility};

    use super::*;

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.to_string(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    fn program_with(id: u32, name: &str, fields: Vec<HirField>) -> HirProgram {
        let mut p = HirProgram::default();
        p.types.push((
            TypeId::new(id),
            HirTypeDef::Struct {
                name: name.into(),
                fields,
                implements: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: Span::dummy(),
            },
        ));
        p
    }

    /// Slots for a bare field list, with no host to consult.
    fn slots(fields: &[HirField]) -> Option<Vec<u32>> {
        slots_for(&HirProgram::default(), TypeId::new(0), fields)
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
        assert_eq!(slots(&fields), Some(vec![1, 0, 2]));
    }

    /// A type already in descending order is not recorded: an entry that
    /// permutes nothing would claim a decision the pass did not take.
    #[test]
    fn test_slots_for_declines_an_already_packed_type() {
        let fields = [field("a", HirType::I64), field("b", HirType::I8)];
        assert_eq!(slots(&fields), None);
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
        assert_eq!(slots(&fields), None);
    }

    /// A single field has no permutation to record.
    #[test]
    fn test_slots_for_declines_a_lone_field() {
        assert_eq!(slots(&[field("only", HirType::I8)]), None);
    }
    /// The pair the feature is: the same three fields, permuted without a
    /// declared repr and left alone with one. One half alone proves nothing.
    #[test]
    fn test_run_permutes_a_plain_record_and_not_a_promised_one() {
        let fields = || {
            vec![
                field("a", HirType::I8),
                field("w", HirType::I64),
                field("b", HirType::I8),
            ]
        };

        let mut plain = program_with(0, "M", fields());
        run(&mut plain);
        assert_eq!(
            plain.field_slots.get(&TypeId::new(0)).map(Vec::as_slice),
            Some([1u32, 0, 2].as_slice()),
            "a plain record in narrow/wide/narrow order is what packing exists for"
        );

        let mut promised = program_with(0, "M", fields());
        promised.layout_repr.insert(TypeId::new(0), LayoutRepr::C);
        run(&mut promised);
        assert!(
            !promised.field_slots.contains_key(&TypeId::new(0)),
            "a promised record keeps the order it was written in"
        );
    }

    /// A packed record is not permuted either, and for the same reason: the
    /// arrangement is the declaration's, not the compiler's. What `@layout(packed)`
    /// adds on top is a flag codegen sets on the emitted body, which this pass
    /// has nothing to say about.
    #[test]
    fn test_run_leaves_a_packed_record_as_declared() {
        let mut p = program_with(
            0,
            "Hdr",
            vec![
                field("magic", HirType::U16),
                field("size", HirType::U32),
                field("flag", HirType::U8),
            ],
        );
        p.layout_repr.insert(TypeId::new(0), LayoutRepr::CPacked);
        run(&mut p);
        assert!(!p.field_slots.contains_key(&TypeId::new(0)));
    }

    #[test]
    fn test_run_is_idempotent() {
        let mut p = program_with(
            0,
            "M",
            vec![
                field("a", HirType::I8),
                field("w", HirType::I64),
                field("b", HirType::I8),
            ],
        );
        run(&mut p);
        let first = p.field_slots.clone();
        run(&mut p);
        assert_eq!(first, p.field_slots);
    }

    /// A class and its base, both with a packable field list.
    fn program_with_hierarchy() -> HirProgram {
        let mut p = HirProgram::default();
        let base_fields = vec![
            field("a", HirType::I8),
            field("b", HirType::I64),
            field("c", HirType::I8),
        ];
        p.types.push((
            TypeId::new(1),
            HirTypeDef::Class {
                name: "Base".into(),
                base: None,
                traits: Vec::new(),
                fields: base_fields.clone(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                facts: Default::default(),
                span: Span::dummy(),
            },
        ));
        let mut derived_fields = base_fields;
        derived_fields.push(field("d", HirType::I64));
        p.types.push((
            TypeId::new(2),
            HirTypeDef::Class {
                name: "Derived".into(),
                base: Some(TypeId::new(1)),
                traits: Vec::new(),
                fields: derived_fields,
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                facts: Default::default(),
                span: Span::dummy(),
            },
        ));
        p
    }

    /// Neither end of an inheritance edge is permuted.
    ///
    /// A base method addresses its fields through the base's arrangement
    /// and runs on a derived instance. Two independent permutations put
    /// one field at two offsets, and the write lands wherever the callee
    /// was compiled against — a flag set by the base that the derived
    /// class reads from a different slot. Nothing goes red, which is why
    /// the exclusion is a test and not a comment.
    #[test]
    fn test_run_leaves_both_ends_of_an_inheritance_edge_as_declared() {
        let mut p = program_with_hierarchy();
        run(&mut p);
        assert!(
            !p.field_slots.contains_key(&TypeId::new(1)),
            "a class that IS a base must keep its declared arrangement"
        );
        assert!(
            !p.field_slots.contains_key(&TypeId::new(2)),
            "a class that HAS a base must keep its declared arrangement"
        );
    }

    /// The exclusion is about the edge, not about being a class: the same
    /// field list in a class with no base and no subclass is still packed,
    /// so the guard above cannot pass by the pass having stopped working.
    #[test]
    fn test_run_still_permutes_a_class_outside_any_hierarchy() {
        let mut p = HirProgram::default();
        p.types.push((
            TypeId::new(1),
            HirTypeDef::Class {
                name: "Alone".into(),
                base: None,
                traits: Vec::new(),
                fields: vec![
                    field("a", HirType::I8),
                    field("b", HirType::I64),
                    field("c", HirType::I8),
                ],
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                facts: Default::default(),
                span: Span::dummy(),
            },
        ));
        run(&mut p);
        assert_eq!(
            p.field_slots.get(&TypeId::new(1)),
            Some(&vec![1, 0, 2]),
            "a class in no hierarchy is packed like any other record"
        );
    }
}
