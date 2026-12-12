//! Unit tests of the `nullable` module.

use axle_common::IntBits;
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::TupleShape;

use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::{self, FnParams};
use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::types::Packing;

use super::*;
use crate::CodegenOptions;

/// Id of the struct (a value type, so a `T | null` over it is tagged) in the
/// fixture program.
const STRUCT_ID: u32 = 0;
/// Id of the class (a reference type, so a `T | null` over it is a pointer)
/// in the fixture program.
const CLASS_ID: u32 = 1;

fn nullable(inner: HirType) -> HirType {
    HirType::Nullable(Box::new(inner))
}

/// The type sema gives the bare `null` literal.
fn null_literal_type() -> HirType {
    nullable(HirType::Unit)
}

fn struct_def(name: &str) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.into(),
        fields: vec![],
        implements: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
    }
}

fn class_def(name: &str) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    }
}

/// A program holding one struct at [`STRUCT_ID`] and one class at
/// [`CLASS_ID`].
fn value_and_reference_hir() -> HirProgram {
    let mut hir = HirProgram::new();
    hir.add_type(struct_def("Point"));
    hir.add_type(class_def("Cell"));
    hir
}

fn codegen<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "nullable_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for a hand-built program")
}

/// `{ i1, i32 }`, the pair a `i32 | null` lowers to.
fn i32_pair<'ctx>(context: &'ctx Context) -> StructRepr<'ctx> {
    let types = context.types();
    types.struct_of(
        &[
            Repr::from(types.bool()),
            Repr::from(types.int(IntBits::B32)),
        ],
        Packing::Padded,
    )
}

/// A `ProgramCodegen` positioned in a `void` probe whose one parameter has
/// the shape `param`. The parameter is an opaque value, so what a lowerer
/// emits over it is not folded away by the builder.
fn probe_with_param<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
    param: impl Into<Repr<'ctx>>,
) -> (ProgramCodegen<'ctx, 'hir>, Value<'ctx>) {
    let cg = codegen(context, hir);
    let signature = FnParams::new().and(param).fn_type_void(context.types());
    let probe = cg.mcg.module.declare_function("probe", signature, None);
    let entry = cg.ir().append_in(probe, "entry");
    cg.ir().position(entry);
    let value = calls::nth_param(probe, 0).expect("the probe declares its one parameter");
    (cg, value)
}

/// Terminates the probe and prints the module, so a test reads what the
/// lowerer emitted and nothing that follows it.
fn finish_probe(cg: &ProgramCodegen<'_, '_>) -> String {
    cg.ir().ret(None).expect("the probe must terminate");
    cg.mcg.module.ir_text()
}

/// The message of an internal refusal; any other outcome fails the test.
fn internal_message(err: CodegenError) -> String {
    match err {
        CodegenError::Internal { message } => message,
        other => panic!("expected an internal refusal, got {other:?}"),
    }
}

/// Value primitives, a value struct and an inline aggregate have no spare
/// bit pattern, so each carries its presence flag beside the value.
#[test]
fn test_is_tagged_nullable_inner_value_shapes_are_tagged() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);
    let tuple = HirType::Tuple(TupleShape::unlabelled(vec![HirType::I8, HirType::I8]));

    assert!(is_tagged_nullable_inner(&cg, &HirType::I32));
    assert!(is_tagged_nullable_inner(&cg, &HirType::Bool));
    assert!(is_tagged_nullable_inner(
        &cg,
        &HirType::User(TypeId::new(STRUCT_ID))
    ));
    assert!(is_tagged_nullable_inner(&cg, &tuple));
}

/// A pointer-shaped inner keeps null as its sentinel: tagging it would add
/// a flag the null compare never reads.
#[test]
fn test_is_tagged_nullable_inner_pointer_shapes_are_not_tagged() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);
    let class = HirType::User(TypeId::new(CLASS_ID));
    let owned = HirType::HeapOwned(Box::new(HirType::I32));

    assert!(!is_tagged_nullable_inner(&cg, &HirType::String));
    assert!(!is_tagged_nullable_inner(&cg, &class));
    assert!(!is_tagged_nullable_inner(&cg, &owned));
    assert!(!is_tagged_nullable_inner(&cg, &HirType::Ptr(None)));
}

/// A struct is told from a class by its definition, not by the spelling of
/// the `User` type both share.
#[test]
fn test_is_tagged_nullable_inner_user_type_follows_its_definition() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);

    let struct_ty = HirType::User(TypeId::new(STRUCT_ID));
    let class_ty = HirType::User(TypeId::new(CLASS_ID));

    assert!(is_tagged_nullable_inner(&cg, &struct_ty));
    assert!(!is_tagged_nullable_inner(&cg, &class_ty));
}

/// Only the nullable wrapper is the pair: the payload on its own is not.
#[test]
fn test_is_tagged_nullable_requires_the_nullable_wrapper() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);
    let struct_ty = HirType::User(TypeId::new(STRUCT_ID));

    assert!(is_tagged_nullable(&cg, &nullable(HirType::I32)));
    assert!(is_tagged_nullable(&cg, &nullable(struct_ty.clone())));
    assert!(!is_tagged_nullable(&cg, &HirType::I32));
    assert!(!is_tagged_nullable(&cg, &struct_ty));
}

#[test]
fn test_is_tagged_nullable_pointer_inner_is_not_a_pair() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);

    assert!(!is_tagged_nullable(&cg, &nullable(HirType::String)));
    assert!(!is_tagged_nullable(
        &cg,
        &nullable(HirType::User(TypeId::new(CLASS_ID)))
    ));
}

/// The `null` literal's own type has a `Unit` payload, which is neither a
/// value primitive nor an aggregate: it is never lowered as a pair itself.
#[test]
fn test_is_tagged_nullable_null_literal_type_is_not_a_pair() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);

    assert!(!is_tagged_nullable(&cg, &null_literal_type()));
}

/// A nullable over an object is its address, through every ownership wrapper
/// and for a trait object too.
#[test]
fn test_is_nullable_object_covers_classes_wrappers_and_trait_objects() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);
    let class = HirType::User(TypeId::new(CLASS_ID));
    let owned_class = HirType::HeapOwned(Box::new(class.clone()));
    let trait_object = HirType::TraitObject {
        trait_id: TypeId::new(CLASS_ID),
        args: vec![],
    };

    assert!(is_nullable_object(&cg, &nullable(class)));
    assert!(is_nullable_object(&cg, &nullable(owned_class)));
    assert!(is_nullable_object(&cg, &nullable(trait_object)));
}

/// A tagged pair is a value, not an address: comparing two of them is not a
/// comparison of two pointers.
#[test]
fn test_is_nullable_object_refuses_tagged_pairs_and_non_objects() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);
    let struct_ty = HirType::User(TypeId::new(STRUCT_ID));

    assert!(!is_nullable_object(&cg, &nullable(struct_ty)));
    assert!(!is_nullable_object(&cg, &nullable(HirType::I32)));
    assert!(!is_nullable_object(&cg, &nullable(HirType::String)));
}

/// The nullable wrapper is part of the question: a bare class is an object
/// but not a `C | null`.
#[test]
fn test_is_nullable_object_requires_the_nullable_wrapper() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let cg = codegen(&context, &hir);

    assert!(!is_nullable_object(
        &cg,
        &HirType::User(TypeId::new(CLASS_ID))
    ));
}

/// A target that is not a tagged nullable takes the value as it is: no
/// wrapper is emitted for a pointer-shaped slot.
#[test]
fn test_lift_into_slot_pointer_shaped_target_passes_the_value_through() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let lifted = lift_into_slot(&cg, &nullable(HirType::String), &HirType::String, pointer)
        .expect("a pointer-shaped slot takes its value unchanged");

    assert_eq!(lifted, pointer);
    assert!(!finish_probe(&cg).contains("insertvalue"));
}

/// The `null` literal flowing into a pointer-shaped slot is the null pointer
/// itself, untouched.
#[test]
fn test_lift_into_slot_null_literal_into_pointer_slot_stays_the_null_pointer() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, _unused) = probe_with_param(&context, &hir, context.types().pointer());
    let null: Value = cg.ir().const_null().into();

    let lifted = lift_into_slot(&cg, &nullable(HirType::String), &null_literal_type(), null)
        .expect("a null pointer fits a pointer-shaped slot");

    assert_eq!(lifted, null);
}

/// A present payload becomes `{ true, value }`: the flag is written and the
/// payload is inserted behind it.
#[test]
fn test_lift_into_slot_payload_is_wrapped_as_a_present_pair() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, payload) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));

    let lifted = lift_into_slot(&cg, &nullable(HirType::I32), &HirType::I32, payload)
        .expect("a payload lifts into its nullable slot");

    assert_eq!(lifted.repr(), Repr::from(i32_pair(&context)));
    assert!(
        !lifted
            .as_struct()
            .expect("a lifted payload is a struct")
            .is_const(),
        "the payload is an opaque value, so the pair is built by an instruction"
    );
    let ir = finish_probe(&cg);
    assert!(ir.contains("insertvalue"));
    assert!(ir.contains("i1 true"));
}

/// The `null` literal becomes `{ false, undef }`: a constant whose present
/// flag reads false.
#[test]
fn test_lift_into_slot_null_literal_is_the_absent_pair() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, unit) = probe_with_param(&context, &hir, context.types().int(IntBits::B8));

    let lifted = lift_into_slot(&cg, &nullable(HirType::I32), &null_literal_type(), unit)
        .expect("the null literal lifts into a tagged slot");

    assert_eq!(lifted.repr(), Repr::from(i32_pair(&context)));
    let flag = present_flag(&cg, lifted)
        .expect("reading the flag of a pair succeeds")
        .expect("a lifted null is a struct");
    assert!(flag.is_const_false());
}

/// The source type decides, not the value's shape: a null literal is absent
/// even when the value handed along already looks like the pair.
#[test]
fn test_lift_into_slot_null_literal_ignores_a_pair_shaped_value() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let lifted = lift_into_slot(&cg, &nullable(HirType::I32), &null_literal_type(), pair)
        .expect("the null literal lifts into a tagged slot");

    let flag = present_flag(&cg, lifted)
        .expect("reading the flag of a pair succeeds")
        .expect("a lifted null is a struct");
    assert!(flag.is_const_false());
}

/// A value that is already the pair is the pair: wrapping it again would
/// store a present flag where the payload belongs.
#[test]
fn test_lift_into_slot_already_nullable_pair_is_passed_through() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));
    let slot = nullable(HirType::I32);

    let lifted = lift_into_slot(&cg, &slot, &slot, pair)
        .expect("a pair flowing into its own slot type is accepted");

    assert_eq!(lifted, pair);
    assert!(!finish_probe(&cg).contains("insertvalue"));
}

/// A source typed `T | null` whose lowered value is a bare payload
/// contradicts itself and is refused.
#[test]
fn test_lift_into_slot_nullable_source_with_bare_payload_is_refused() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, payload) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
    let slot = nullable(HirType::I32);

    let err = lift_into_slot(&cg, &slot, &slot, payload)
        .expect_err("a nullable-typed value that is not a pair is refused");

    assert_eq!(internal_message(err), msg::NULLABLE_VALUE_NOT_IN_SLOT_SHAPE);
}

/// A source typed as the bare payload whose lowered value is already the
/// pair is refused instead of being wrapped a second time.
#[test]
fn test_lift_into_slot_payload_source_with_pair_value_is_refused() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let err = lift_into_slot(&cg, &nullable(HirType::I32), &HirType::I32, pair)
        .expect_err("a payload-typed pair is refused");

    assert_eq!(internal_message(err), msg::NULLABLE_PAYLOAD_ALREADY_A_PAIR);
}

/// A payload that is itself a struct is still wrapped: its shape cannot be
/// mistaken for the wrapper because the source type is what decides.
#[test]
fn test_lift_into_slot_struct_payload_is_wrapped_not_passed_through() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let tuple = HirType::Tuple(TupleShape::unlabelled(vec![HirType::Bool, HirType::I32]));
    let (cg, payload) = probe_with_param(&context, &hir, i32_pair(&context));

    let lifted = lift_into_slot(&cg, &nullable(tuple.clone()), &tuple, payload)
        .expect("a struct payload lifts into its nullable slot");

    assert_eq!(lifted.repr().to_string(), "{ i1, { i1, i32 } }");
}

/// A tagged target takes only the pair; a bare payload reaching a `return`
/// slot is refused.
#[test]
fn test_expect_slot_shape_tagged_target_refuses_a_bare_value() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, payload) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));

    let err = expect_slot_shape(&cg, &nullable(HirType::I32), payload)
        .expect_err("a bare payload is not the pair");

    assert_eq!(internal_message(err), msg::NULLABLE_VALUE_NOT_IN_SLOT_SHAPE);
}

#[test]
fn test_expect_slot_shape_tagged_target_accepts_the_pair() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let accepted =
        expect_slot_shape(&cg, &nullable(HirType::I32), pair).expect("the pair fits its own slot");

    assert_eq!(accepted, pair);
}

/// Any other target imposes no shape.
#[test]
fn test_expect_slot_shape_other_targets_accept_the_value_unchanged() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let pointer_slot = expect_slot_shape(&cg, &nullable(HirType::String), pointer)
        .expect("a pointer-shaped slot accepts a pointer");
    let plain_slot = expect_slot_shape(&cg, &HirType::String, pointer)
        .expect("a non-nullable slot imposes no shape");

    assert_eq!(pointer_slot, pointer);
    assert_eq!(plain_slot, pointer);
}

/// The flag is field 0, one bit wide, read by an `extractvalue`.
#[test]
fn test_present_flag_of_a_pair_is_an_extracted_bit() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let flag = present_flag(&cg, pair)
        .expect("reading the flag succeeds")
        .expect("a pair is a struct");

    assert_eq!(flag.as_int().bits(), 1);
    assert!(finish_probe(&cg).contains("extractvalue"));
}

/// A value that is not a struct has no flag: the answer is `None`, not an
/// error, so the caller picks the pointer path.
#[test]
fn test_present_flag_of_a_non_struct_is_none() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let flag = present_flag(&cg, pointer).expect("a non-struct is not an error");

    assert!(flag.is_none());
}

#[test]
fn test_extract_value_reads_the_payload_field_of_a_pair() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let payload = extract_value(&cg, pair).expect("a pair holds a payload");

    assert_eq!(
        payload.repr(),
        Repr::from(context.types().int(IntBits::B32))
    );
    assert!(finish_probe(&cg).contains("extractvalue"));
}

#[test]
fn test_extract_value_of_a_non_struct_is_refused() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let err = extract_value(&cg, pointer).expect_err("a pointer has no payload field");

    assert_eq!(internal_message(err), msg::NULLABLE_TAGGED_NOT_STRUCT);
}

/// For a pair the present polarity is the flag itself: no negation is
/// emitted, and the payload flows on.
#[test]
fn test_test_and_value_tagged_present_uses_the_flag_without_negation() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let (flag, payload) = test_and_value(&cg, &nullable(HirType::I32), pair, NullTest::Present)
        .expect("a pair splits into flag and payload");

    assert_eq!(flag.as_int().bits(), 1);
    assert_eq!(
        payload.repr(),
        Repr::from(context.types().int(IntBits::B32))
    );
    assert!(!finish_probe(&cg).contains("xor"));
}

/// The absent polarity is one negation of the flag, so a `cond_br` can take
/// the fallback edge on it directly.
#[test]
fn test_test_and_value_tagged_absent_negates_the_flag() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pair) = probe_with_param(&context, &hir, i32_pair(&context));

    let (flag, _payload) = test_and_value(&cg, &nullable(HirType::I32), pair, NullTest::Absent)
        .expect("a pair splits into flag and payload");

    assert_eq!(flag.as_int().bits(), 1);
    assert!(finish_probe(&cg).contains("xor"));
}

/// A pointer-shaped nullable is its own value and the compare is the flag:
/// present is `!= null`.
#[test]
fn test_test_and_value_pointer_present_compares_not_equal_to_null() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let (_flag, value) =
        test_and_value(&cg, &nullable(HirType::String), pointer, NullTest::Present)
            .expect("a pointer splits into flag and itself");

    assert_eq!(value, pointer);
    let ir = finish_probe(&cg);
    assert!(ir.contains("icmp ne ptr"));
    assert!(!ir.contains("icmp eq ptr"));
}

#[test]
fn test_test_and_value_pointer_absent_compares_equal_to_null() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let class_slot = nullable(HirType::User(TypeId::new(CLASS_ID)));
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let (_flag, value) = test_and_value(&cg, &class_slot, pointer, NullTest::Absent)
        .expect("an object pointer splits into flag and itself");

    assert_eq!(value, pointer);
    let ir = finish_probe(&cg);
    assert!(ir.contains("icmp eq ptr"));
    assert!(!ir.contains("icmp ne ptr"));
}

/// A pointer-shaped type whose value is not a pointer contradicts sema and
/// is refused rather than compared.
#[test]
fn test_test_and_value_pointer_type_with_non_pointer_value_is_refused() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, integer) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));

    let err = test_and_value(&cg, &nullable(HirType::String), integer, NullTest::Present)
        .expect_err("an integer is not a nullable pointer");

    assert_eq!(internal_message(err), msg::NULL_COALESCE_LHS_NOT_PTR);
}

/// A tagged type whose value is not a struct contradicts the mapper and is
/// refused.
#[test]
fn test_test_and_value_tagged_type_with_non_struct_value_is_refused() {
    let context = Context::new();
    let hir = value_and_reference_hir();
    let (cg, pointer) = probe_with_param(&context, &hir, context.types().pointer());

    let err = test_and_value(&cg, &nullable(HirType::I32), pointer, NullTest::Present)
        .expect_err("a pointer is not a tagged pair");

    assert_eq!(internal_message(err), msg::NULLABLE_TAGGED_NOT_STRUCT);
}
