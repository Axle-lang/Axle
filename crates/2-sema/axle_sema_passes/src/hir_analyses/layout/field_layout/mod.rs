//! Field layout — the physical slot each field occupies.
//!
//! Entry: a whole [`HirProgram`] after the type table is final. Exit:
//! [`HirProgram::field_slots`], read by codegen's `phys_field_index` — the one
//! translation point between a source field index and an LLVM struct slot.
//!
//! This module is the **policy**: which types are packed and which are left as
//! declared, and whether the arrangement is the compiler's to choose at all
//! ([`HirProgram::layout_repr`]). The ordering and padding arithmetic is
//! [`axle_common::layout::solve`], which knows nothing about Axle, and how big
//! the record actually is comes from the target's own datalayout at the codegen
//! boundary, so the same number is never computed twice.
//!
//! [`rank`] permutes the records whose arrangement is the compiler's, sorted by
//! descending alignment. A stdlib type, a throwable class and an `async fn`
//! frame carry a layout frozen elsewhere — in `stdlib.bc`, in the runtime's
//! `ExceptionPayload` ABI, in the coroutine frame's — so `run` also excludes
//! `is_stdlib_build` (the self-build bakes every layout into the embedded
//! `stdlib.bc`), `async_frames`, `inheritance_chains` and types of fewer than
//! two fields. Declaration order breaks every tie, so two runs over one program
//! produce the same permutations.
//!
//! The table stores **the identity by omission**. A type this pass did not touch
//! is laid out exactly as declared, which is what makes an excluded type, a
//! skipped pass, or a disabled feature cost density and nothing else.
//!
//! The rank is a coarse, target-independent proxy (`align_rank`), not the ABI's
//! answer — that belongs to the target, on the other side of the pipeline. A
//! mis-ranked field produces a layout that is merely less dense, because codegen
//! emits whatever order the slots say and every access maps through the same
//! table: **no ranking makes a program wrong, only fatter.** That asymmetry is
//! what lets sema decide this without owning the target's ABI.
//!
//! The slot is a **layout** fact and field **indices** are unchanged: sema keeps
//! stamping `HirFieldExpr.index` in declaration order, the synthesised
//! destructor still releases fields in reverse declaration order, and the
//! stdlib metadata still exports them as written. Only codegen's final
//! addressing consults the permutation.

mod rank;
mod slots;

pub(crate) use slots::run;

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::{HirType, LayoutRepr};

    use axle_hir::program::{HirField, HirProgram, HirTypeDef};

    use super::slots::*;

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
