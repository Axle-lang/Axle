//! Unit tests of the `rtti_tag` module.

use axle_common::IntBits;
use axle_diagnostics::Span;
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::RttiLayout;

use axle_hir::program::{ClassFacts, HirField, HirProgram, HirTypeDef};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::{self, FnParams};
use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::types::Packing;

use super::*;
use crate::CodegenOptions;

/// Id of the polymorphic class, which carries the leading tag.
const POLY: u32 = 0;
/// Id of the class sema proved monomorphic, which carries no tag.
const MONO: TypeId = TypeId::new(1);
/// Id of the exception, whose tag trails its fields.
const BOOM: u32 = 2;
/// Id of the struct, which is never tagged.
const RECORD: TypeId = TypeId::new(3);
/// An id no definition carries.
const UNKNOWN: TypeId = TypeId::new(99);
/// User fields of the polymorphic and the monomorphic class.
const CLASS_FIELDS: u32 = 2;
/// User fields of the exception: the trailing tag sits at this index.
const BOOM_FIELDS: u32 = 3;

fn field(index: u32) -> HirField {
    HirField {
        name: format!("f{index}"),
        ty: HirType::I32,
        span: Span::dummy(),
        visibility: Visibility::Public,
    }
}

fn fields(count: u32) -> Vec<HirField> {
    (0..count).map(field).collect()
}

fn class_def(name: &str, rtti: RttiLayout) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: fields(CLASS_FIELDS),
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
        facts: ClassFacts {
            rtti,
            ..Default::default()
        },
    }
}

fn exception_def(name: &str) -> HirTypeDef {
    HirTypeDef::Exception {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: fields(BOOM_FIELDS),
        methods: vec![],
        span: Span::dummy(),
    }
}

fn struct_def(name: &str) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.into(),
        fields: fields(CLASS_FIELDS),
        traits: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
    }
}

/// `Poly` ([`POLY`]), `Mono` ([`MONO`]), `Boom` ([`BOOM`]) and `Record`
/// ([`RECORD`]), in that id order.
fn fixture() -> HirProgram {
    let mut hir = HirProgram::new();
    hir.add_type(class_def("Poly", RttiLayout::Tagged));
    hir.add_type(class_def("Mono", RttiLayout::Tagless));
    hir.add_type(exception_def("Boom"));
    hir.add_type(struct_def("Record"));
    hir
}

fn codegen<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "rtti_tag_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for a hand-built program")
}

/// A `ProgramCodegen` positioned in a `void` probe taking one pointer, the
/// stand-in for a freshly allocated instance.
fn probe<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> (ProgramCodegen<'ctx, 'hir>, Pointer<'ctx>) {
    let cg = codegen(context, hir);
    let signature = FnParams::new()
        .and(context.types().pointer())
        .fn_type_void(context.types());
    let function = cg.mcg.module.declare_function("probe", signature, None);
    let entry = cg.ir().append_in(function, "entry");
    cg.ir().position(entry);
    let instance = calls::nth_param(function, 0)
        .expect("the probe declares its one parameter")
        .as_pointer()
        .expect("the probe's parameter is a pointer");
    (cg, instance)
}

/// The struct a class of `field_types` lowers to, registered under `name`.
fn instance_struct<'ctx>(
    context: &'ctx Context,
    name: &str,
    field_types: &[Repr<'ctx>],
) -> StructRepr<'ctx> {
    let st = context.types().named_struct(name);
    st.set_body(field_types, Packing::Padded);
    st
}

fn i32_repr(context: &Context) -> Repr<'_> {
    Repr::from(context.types().int(IntBits::B32))
}

/// Terminates the probe and prints the module.
fn finish_probe(cg: &ProgramCodegen<'_, '_>) -> String {
    cg.ir().ret(None).expect("the probe must terminate");
    cg.mcg.module.ir_text()
}

/// The leading header belongs to a polymorphic normal class alone: a
/// throwable keeps its tag trailing, a tagless class has none, and a value
/// type or an id nothing defines never has one.
#[test]
fn test_class_has_rtti_header_only_for_a_tagged_normal_class() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert!(cg.class_has_rtti_header(TypeId::new(POLY)));
    assert!(!cg.class_has_rtti_header(MONO));
    assert!(!cg.class_has_rtti_header(TypeId::new(BOOM)));
    assert!(!cg.class_has_rtti_header(RECORD));
    assert!(!cg.class_has_rtti_header(UNKNOWN));
}

/// The stamp gate: a slot exists for a header class and for a throwable,
/// and for nothing else.
#[test]
fn test_class_carries_tag_covers_header_and_throwable_classes_only() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert!(cg.class_carries_tag(TypeId::new(POLY)));
    assert!(cg.class_carries_tag(TypeId::new(BOOM)));
    assert!(!cg.class_carries_tag(MONO));
    assert!(!cg.class_carries_tag(RECORD));
    assert!(!cg.class_carries_tag(UNKNOWN));
}

#[test]
fn test_class_header_slots_is_one_for_a_header_class_and_zero_elsewhere() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(cg.class_header_slots(TypeId::new(POLY)), CLASS_HEADER_SLOTS);
    assert_eq!(cg.class_header_slots(MONO), 0);
    assert_eq!(cg.class_header_slots(TypeId::new(BOOM)), 0);
    assert_eq!(cg.class_header_slots(RECORD), 0);
}

/// A header class's tag is slot 0; a throwable's is one past its last user
/// field, which keeps `message` at offset 0.
#[test]
fn test_tag_slot_index_is_leading_for_a_header_class_and_trailing_for_a_throwable() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(cg.tag_slot_index(TypeId::new(POLY)), 0);
    assert_eq!(cg.tag_slot_index(TypeId::new(BOOM)), BOOM_FIELDS);
}

/// A non-class has no user field count to place a tag past.
#[test]
fn test_class_field_count_of_a_non_class_is_zero() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(cg.class_field_count(RECORD), 0);
    assert_eq!(cg.class_field_count(UNKNOWN), 0);
    assert_eq!(cg.class_field_count(TypeId::new(POLY)), CLASS_FIELDS);
}

/// Only a header class shifts its user fields; every other shape maps its
/// logical index straight to its physical one.
#[test]
fn test_phys_field_index_shifts_only_past_a_leading_header() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert_eq!(
        cg.phys_field_index(TypeId::new(POLY), FieldIndex::new(0)),
        CLASS_HEADER_SLOTS
    );
    assert_eq!(
        cg.phys_field_index(TypeId::new(POLY), FieldIndex::new(1)),
        1 + CLASS_HEADER_SLOTS
    );
    assert_eq!(cg.phys_field_index(MONO, FieldIndex::new(1)), 1);
    assert_eq!(
        cg.phys_field_index(TypeId::new(BOOM), FieldIndex::new(2)),
        2
    );
    assert_eq!(cg.phys_field_index(RECORD, FieldIndex::new(1)), 1);
}

/// Sema's permutation reorders the user fields among themselves, and the
/// header then sits in front of the permuted body.
#[test]
fn test_phys_field_index_applies_the_permutation_before_the_header_shift() {
    let mut hir = fixture();
    hir.field_slots.insert(TypeId::new(POLY), vec![1, 0]);
    hir.field_slots.insert(TypeId::new(BOOM), vec![2, 0, 1]);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        cg.phys_field_index(TypeId::new(POLY), FieldIndex::new(0)),
        1 + CLASS_HEADER_SLOTS
    );
    assert_eq!(
        cg.phys_field_index(TypeId::new(POLY), FieldIndex::new(1)),
        CLASS_HEADER_SLOTS
    );
    assert_eq!(
        cg.phys_field_index(TypeId::new(BOOM), FieldIndex::new(0)),
        2
    );
    assert_eq!(
        cg.phys_field_index(TypeId::new(BOOM), FieldIndex::new(1)),
        0
    );
}

/// A throwable's tag is its per-compilation id, the number `main`
/// registers under the class name.
#[test]
fn test_rtti_tag_value_of_a_throwable_is_its_type_id() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    let tag = cg
        .rtti_tag_value(TypeId::new(BOOM))
        .expect("a throwable has a tag");

    assert_eq!(tag, BOOM);
}

/// A normal class's tag is the hash of its name and not its id: the id is
/// renumbered when the stdlib's blobs merge.
#[test]
fn test_rtti_tag_value_of_a_normal_class_is_the_hash_of_its_name() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    let tag = cg
        .rtti_tag_value(TypeId::new(POLY))
        .expect("a normal class has a tag");

    assert_eq!(tag, abi::rtti::tag_for_name("Poly"));
    assert_ne!(tag, POLY);
}

/// The declaring module is part of the identity, so two classes of one name
/// in different modules do not share a tag.
#[test]
fn test_rtti_tag_value_hashes_the_module_qualified_name() {
    let mut hir = fixture();
    hir.set_type_module(TypeId::new(POLY), "std/net");
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let tag = cg
        .rtti_tag_value(TypeId::new(POLY))
        .expect("a normal class has a tag");

    assert_eq!(tag, abi::rtti::tag_for_name("std/net.Poly"));
    assert_ne!(tag, abi::rtti::tag_for_name("Poly"));
}

/// A type with no recoverable name is refused: the layout that reserved a
/// slot and the definition behind it disagree.
#[test]
fn test_rtti_tag_value_of_an_unnamed_type_is_refused() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    let err = cg
        .rtti_tag_value(UNKNOWN)
        .expect_err("an id with no definition has no name to hash");

    match err {
        CodegenError::Internal { message } => {
            assert_eq!(message, msg::rtti_tag_type_has_no_name(UNKNOWN));
        }
        other => panic!("expected an internal refusal, got {other:?}"),
    }
}

/// The constant has the slot's declared width and the tag's value, so a case
/// label and the stamped word cannot differ.
#[test]
fn test_rtti_tag_const_has_the_declared_width_and_the_tag_value() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    let constant = cg
        .rtti_tag_const(TypeId::new(POLY))
        .expect("a normal class has a tag constant");

    assert_eq!(constant.bits(), abi::rtti::TAG_KIND.bits());
    assert_eq!(
        constant.zero_extended(),
        Some(u64::from(abi::rtti::tag_for_name("Poly")))
    );
}

#[test]
fn test_rtti_tag_const_of_a_throwable_carries_its_type_id() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    let constant = cg
        .rtti_tag_const(TypeId::new(BOOM))
        .expect("a throwable has a tag constant");

    assert_eq!(constant.zero_extended(), Some(u64::from(BOOM)));
}

#[test]
fn test_rtti_tag_const_propagates_the_unnamed_type_refusal() {
    let context = Context::new();
    let hir = fixture();
    let cg = codegen(&context, &hir);

    assert!(cg.rtti_tag_const(UNKNOWN).is_err());
}

/// A receiver of unknown class is read at its own address, as the tag word
/// itself: no GEP, so no offset to disagree with a layout.
#[test]
fn test_header_tag_ptr_is_the_object_address_holding_a_tag_word() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);

    let slot = cg.header_tag_ptr(instance);

    assert_eq!(slot.ptr(), instance);
    assert_eq!(
        slot.holds(),
        Repr::from(cg.ir().int_type_of(abi::rtti::TAG_KIND))
    );
    assert!(!finish_probe(&cg).contains("getelementptr"));
}

/// A header class's slot is field 0 of its struct.
#[test]
fn test_tag_slot_ptr_of_a_header_class_addresses_field_zero() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let st = instance_struct(&context, "Poly", &[tag, tag, tag]);

    let slot = cg
        .tag_slot_ptr(st, instance, TypeId::new(POLY))
        .expect("the struct declares the tag slot");

    assert_eq!(slot.holds(), tag);
    assert!(finish_probe(&cg).contains("i32 0, i32 0"));
}

/// A throwable's slot is the field past its user fields.
#[test]
fn test_tag_slot_ptr_of_a_throwable_addresses_the_trailing_field() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let st = instance_struct(&context, "Boom", &[tag, tag, tag, tag]);

    cg.tag_slot_ptr(st, instance, TypeId::new(BOOM))
        .expect("the struct declares the trailing tag slot");

    assert!(finish_probe(&cg).contains(&format!("i32 0, i32 {BOOM_FIELDS}")));
}

/// A struct body that omits the slot the layout reserved is refused rather
/// than addressed past its end.
#[test]
fn test_tag_slot_ptr_refuses_a_struct_without_the_trailing_slot() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let too_short = instance_struct(&context, "Short", &[tag]);

    assert!(cg
        .tag_slot_ptr(too_short, instance, TypeId::new(BOOM))
        .is_err());
}

/// The stamp writes the hash of the class's name into its leading slot.
#[test]
fn test_stamp_tag_stores_the_name_hash_for_a_header_class() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let st = instance_struct(&context, "Poly", &[tag, tag, tag]);

    cg.stamp_tag(st, instance, TypeId::new(POLY))
        .expect("a header class is stamped");

    let expected = abi::rtti::tag_for_name("Poly");
    let ir = finish_probe(&cg);
    assert!(ir.contains(&format!("store i32 {}", expected as i32)));
    assert!(ir.contains("i32 0, i32 0"));
}

/// A throwable is stamped with its type id at the trailing slot.
#[test]
fn test_stamp_tag_stores_the_type_id_for_a_throwable() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let st = instance_struct(&context, "Boom", &[tag, tag, tag, tag]);

    cg.stamp_tag(st, instance, TypeId::new(BOOM))
        .expect("a throwable is stamped");

    let ir = finish_probe(&cg);
    assert!(ir.contains(&format!("store i32 {BOOM}")));
    assert!(ir.contains(&format!("i32 0, i32 {BOOM_FIELDS}")));
}

/// A class with no slot stamps nothing: a store would land past its fields.
#[test]
fn test_stamp_tag_of_a_tagless_class_emits_nothing() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let st = instance_struct(&context, "Mono", &[tag, tag]);

    cg.stamp_tag(st, instance, MONO)
        .expect("a tagless class is a no-op");

    let ir = finish_probe(&cg);
    assert!(!ir.contains("store"));
    assert!(!ir.contains("getelementptr"));
}

#[test]
fn test_stamp_tag_of_a_struct_emits_nothing() {
    let context = Context::new();
    let hir = fixture();
    let (cg, instance) = probe(&context, &hir);
    let tag = i32_repr(&context);
    let st = instance_struct(&context, "Record", &[tag, tag]);

    cg.stamp_tag(st, instance, RECORD)
        .expect("a value type is a no-op");

    assert!(!finish_probe(&cg).contains("store"));
}
