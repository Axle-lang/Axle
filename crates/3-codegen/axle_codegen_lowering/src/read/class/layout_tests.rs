//! Unit tests of the `layout` module.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;

use axle_hir::program::{HirField, HirProgram, HirTypeDef};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use super::*;
use crate::CodegenOptions;

/// Id of the class stored inline or behind a pointer by the host.
const CHILD: TypeId = TypeId::new(0);
/// Id of the class whose fields the tests place and inline.
const HOST: TypeId = TypeId::new(1);
/// Id of a struct with two declared fields.
const RECORD: TypeId = TypeId::new(2);
/// An id no definition carries.
const UNKNOWN: TypeId = TypeId::new(99);

/// Declaration index of the plain `i32` field of the host.
const PLAIN_FIELD: FieldIndex = FieldIndex::new(0);
/// Declaration index of the owned-child field the analysis may inline.
const CHILD_FIELD: FieldIndex = FieldIndex::new(1);
/// Declaration index of a second owned-child field, left behind a pointer.
const POINTER_FIELD: FieldIndex = FieldIndex::new(2);
/// Declaration index of an owned field whose payload is not a class.
const OWNED_SCALAR_FIELD: FieldIndex = FieldIndex::new(3);
/// Declaration index of a field declared `i32 | null`.
const NULLABLE_FIELD: FieldIndex = FieldIndex::new(4);
/// Stored fields of the host.
const HOST_FIELDS: usize = 5;
/// Stored fields of the record.
const RECORD_FIELDS: usize = 2;
/// A declaration index past the host's last field.
const PAST_THE_END: FieldIndex = FieldIndex::new(9);

fn field(name: &str, ty: HirType) -> HirField {
    HirField {
        name: name.into(),
        ty,
        span: Span::dummy(),
        visibility: Visibility::Public,
    }
}

fn class_with_fields(name: &str, fields: Vec<HirField>) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields,
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    }
}

fn owned(inner: HirType) -> HirType {
    HirType::HeapOwned(Box::new(inner))
}

/// `Child` ([`CHILD`]), `Host` ([`HOST`]) with the five fields the field
/// constants name, and `Record` ([`RECORD`]) with two.
fn fixture() -> HirProgram {
    let child = HirType::User(CHILD);
    let mut hir = HirProgram::new();
    hir.add_type(class_with_fields("Child", vec![]));
    hir.add_type(class_with_fields(
        "Host",
        vec![
            field("plain", HirType::I32),
            field("inlined", owned(child.clone())),
            field("pointed", owned(child)),
            field("scalar", owned(HirType::I32)),
            field("maybe", HirType::Nullable(Box::new(HirType::I32))),
        ],
    ));
    hir.add_type(HirTypeDef::Struct {
        name: "Record".into(),
        fields: vec![field("a", HirType::I32), field("b", HirType::I64)],
        traits: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
    });
    hir
}

fn codegen<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "layout_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for a hand-built program")
}

fn host() -> TypeId {
    HOST
}

#[test]
fn test_field_count_is_the_declared_field_count() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(field_count(&cg, host()), HOST_FIELDS);
    assert_eq!(field_count(&cg, RECORD), RECORD_FIELDS);
    assert_eq!(field_count(&cg, CHILD), 0);
}

/// An id with no definition stores no fields; it is never confused with a
/// type that was found and has none.
#[test]
fn test_field_count_of_an_unknown_id_is_zero() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(field_count(&cg, UNKNOWN), 0);
}

#[test]
fn test_field_slots_returns_the_permutation_when_it_matches_the_field_list() {
    let mut hir = fixture();
    let permutation = vec![4, 3, 2, 1, 0];
    hir.field_slots.insert(host(), permutation.clone());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slots(&cg, host()), Some(permutation.as_slice()));
}

/// A type sema declined to permute is laid out as declared.
#[test]
fn test_field_slots_without_an_entry_is_none() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slots(&cg, host()), None);
}

/// A table whose length disagrees with the field list is not applied at
/// all: two fields could otherwise land on one slot.
#[test]
fn test_field_slots_with_a_length_mismatch_is_none() {
    let mut hir = fixture();
    hir.field_slots.insert(host(), vec![1, 0]);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slots(&cg, host()), None);
}

/// A table longer than the list is refused as well as a shorter one.
#[test]
fn test_field_slots_longer_than_the_field_list_is_none() {
    let mut hir = fixture();
    hir.field_slots.insert(RECORD, vec![2, 1, 0]);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slots(&cg, RECORD), None);
}

#[test]
fn test_field_slot_translates_each_declaration_index_through_the_permutation() {
    let mut hir = fixture();
    hir.field_slots.insert(RECORD, vec![1, 0]);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slot(&cg, RECORD, FieldIndex::new(0)), 1);
    assert_eq!(field_slot(&cg, RECORD, FieldIndex::new(1)), 0);
}

#[test]
fn test_field_slot_without_a_table_is_the_declaration_index() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slot(&cg, host(), CHILD_FIELD), u32::from(CHILD_FIELD));
}

/// An index past the permutation is returned as it came, never indexed
/// out of bounds.
#[test]
fn test_field_slot_past_the_permutation_is_the_declaration_index() {
    let mut hir = fixture();
    hir.field_slots.insert(RECORD, vec![1, 0]);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        field_slot(&cg, RECORD, PAST_THE_END),
        u32::from(PAST_THE_END)
    );
}

/// A table that is not applied wholesale is not applied piecewise: the
/// mismatched permutation leaves every index where it was declared.
#[test]
fn test_field_slot_ignores_a_table_that_field_slots_refuses() {
    let mut hir = fixture();
    hir.field_slots.insert(host(), vec![4, 3]);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(field_slot(&cg, host(), PLAIN_FIELD), u32::from(PLAIN_FIELD));
    assert_eq!(field_slot(&cg, host(), CHILD_FIELD), u32::from(CHILD_FIELD));
}

#[test]
fn test_layout_repr_reads_the_declared_layout_of_its_own_type() {
    let mut hir = fixture();
    hir.layout_repr.insert(host(), LayoutRepr::CPacked);
    hir.layout_repr.insert(RECORD, LayoutRepr::C);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(layout_repr(&cg, host()), Some(LayoutRepr::CPacked));
    assert_eq!(layout_repr(&cg, RECORD), Some(LayoutRepr::C));
}

/// An ordinary type declares no layout, so it is free to be packed.
#[test]
fn test_layout_repr_of_an_ordinary_type_is_none() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(layout_repr(&cg, host()), None);
}

#[test]
fn test_inlined_child_names_the_class_stored_inside_a_chosen_field() {
    let mut hir = fixture();
    hir.inline_fields
        .insert(host(), HashSet::from([CHILD_FIELD]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(inlined_child(&cg, host(), CHILD_FIELD), Some(CHILD));
}

/// Only the fields sema chose are inline: a sibling of the same type stays
/// a pointer.
#[test]
fn test_inlined_child_of_an_unchosen_field_is_none() {
    let mut hir = fixture();
    hir.inline_fields
        .insert(host(), HashSet::from([CHILD_FIELD]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(inlined_child(&cg, host(), POINTER_FIELD), None);
}

#[test]
fn test_inlined_child_without_any_entry_is_none() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(inlined_child(&cg, host(), CHILD_FIELD), None);
}

/// A chosen field whose declared type is not an owned class is not inline:
/// the shape check holds even when the sema decision says otherwise.
#[test]
fn test_inlined_child_refuses_a_chosen_field_that_is_not_an_owned_class() {
    let mut hir = fixture();
    hir.inline_fields.insert(
        host(),
        HashSet::from([PLAIN_FIELD, OWNED_SCALAR_FIELD, NULLABLE_FIELD]),
    );
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(inlined_child(&cg, host(), PLAIN_FIELD), None);
    assert_eq!(inlined_child(&cg, host(), OWNED_SCALAR_FIELD), None);
    assert_eq!(inlined_child(&cg, host(), NULLABLE_FIELD), None);
}

/// A chosen index the type does not declare answers `None` rather than
/// indexing past its fields.
#[test]
fn test_inlined_child_of_an_index_past_the_fields_is_none() {
    let mut hir = fixture();
    hir.inline_fields
        .insert(host(), HashSet::from([PAST_THE_END]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(inlined_child(&cg, host(), PAST_THE_END), None);
}

/// A host with no definition cannot have an inline child, whatever the
/// table claims.
#[test]
fn test_inlined_child_of_an_unknown_host_is_none() {
    let mut hir = fixture();
    hir.inline_fields
        .insert(UNKNOWN, HashSet::from([CHILD_FIELD]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(inlined_child(&cg, UNKNOWN, CHILD_FIELD), None);
}

#[test]
fn test_has_inlined_children_is_true_when_any_field_is_inline() {
    let mut hir = fixture();
    hir.inline_fields
        .insert(host(), HashSet::from([CHILD_FIELD]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(has_inlined_children(&cg, host()));
    assert!(!has_inlined_children(&cg, CHILD));
}

/// A choice that fails the shape check inlines nothing, so the host's body
/// has no ordering constraint against its children.
#[test]
fn test_has_inlined_children_ignores_a_choice_that_is_not_an_owned_class() {
    let mut hir = fixture();
    hir.inline_fields
        .insert(host(), HashSet::from([PLAIN_FIELD, PAST_THE_END]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(!has_inlined_children(&cg, host()));
}

/// The load reads the declared type, so a field declared `i32 | null` is
/// answered as nullable, not as the `i32` an access expression shows.
#[test]
fn test_field_type_is_the_declared_type_of_the_field() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert!(matches!(
        field_type(&cg, host(), PLAIN_FIELD),
        Some(HirType::I32)
    ));
    assert!(matches!(
        field_type(&cg, host(), NULLABLE_FIELD),
        Some(HirType::Nullable(inner)) if matches!(**inner, HirType::I32)
    ));
}

#[test]
fn test_field_type_past_the_fields_or_of_an_unknown_type_is_none() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert!(field_type(&cg, host(), PAST_THE_END).is_none());
    assert!(field_type(&cg, UNKNOWN, PLAIN_FIELD).is_none());
}
