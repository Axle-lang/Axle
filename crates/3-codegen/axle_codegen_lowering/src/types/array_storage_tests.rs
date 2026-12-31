//! A slot and the values that go through it agree on one width, whatever the element.

use axle_hir_core::ty::ArraySize;

use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::{self, FnParams};
use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::types::Repr;

use super::*;
use crate::CodegenOptions;

/// One element of each family a slot can hold.
fn elements() -> Vec<HirType> {
    vec![
        HirType::Bool,
        HirType::Char,
        HirType::Unit,
        HirType::I8,
        HirType::U8,
        HirType::I16,
        HirType::I32,
        HirType::U64,
        HirType::F32,
        HirType::F64,
        HirType::String,
        HirType::Ptr(None),
        HirType::Nullable(Box::new(HirType::Bool)),
        HirType::Future(Box::new(HirType::Bool)),
        HirType::Array {
            elem: Box::new(HirType::Bool),
            size: ArraySize::Static(3),
        },
    ]
}

/// A codegen positioned in a probe that takes one value of the type `param` picks.
fn probe<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
    param: impl Fn(&ProgramCodegen<'ctx, 'hir>) -> Repr<'ctx>,
) -> (ProgramCodegen<'ctx, 'hir>, Value<'ctx>) {
    let cg = ProgramCodegen::new_with_opts(
        context,
        "array_storage_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("an empty program has a codegen");
    let signature = FnParams::new()
        .and(param(&cg))
        .fn_type_void(context.types());
    let function = cg.mcg.module.declare_function("probe", signature, None);
    let entry = cg.ir().append_in(function, "entry");
    cg.ir().position(entry);
    let value = calls::nth_param(function, 0).expect("the probe declares its one parameter");
    (cg, value)
}

fn value_type<'ctx>(cg: &ProgramCodegen<'ctx, '_>, elem: &HirType) -> Repr<'ctx> {
    cg.mcg.type_mapper.map(elem).expect("the element maps")
}

fn slot_type<'ctx>(cg: &ProgramCodegen<'ctx, '_>, elem: &HirType) -> Repr<'ctx> {
    let storage = cg.mcg.type_mapper.array_elem_storage_type(elem);
    storage.expect("the element has a storage")
}

#[test]
fn test_widen_to_storage_gives_the_type_of_the_slot() {
    let context = Context::new();
    let hir = HirProgram::default();
    for elem in elements() {
        let (cg, value) = probe(&context, &hir, |cg| value_type(cg, &elem));
        let stored = widen_to_storage(&cg, value, &elem).expect("a value enters its slot");
        assert!(stored.repr() == slot_type(&cg, &elem), "{elem:?}");
    }
}

#[test]
fn test_narrow_to_hir_gives_the_type_of_the_value() {
    let context = Context::new();
    let hir = HirProgram::default();
    for elem in elements() {
        let (cg, slot) = probe(&context, &hir, |cg| slot_type(cg, &elem));
        let read = narrow_to_hir(&cg, slot, &elem).expect("a slot reads as its value");
        assert!(read.repr() == value_type(&cg, &elem), "{elem:?}");
    }
}

/// A store forwarded to a read, and a slot copied to another, already have the width asked
/// for: neither is converted twice.
#[test]
fn test_bool_slot_conversions_leave_a_value_of_the_right_width_alone() {
    let context = Context::new();
    let hir = HirProgram::default();
    let (cg, value) = probe(&context, &hir, |cg| value_type(cg, &HirType::Bool));
    assert!(narrow_to_hir(&cg, value, &HirType::Bool).expect("an i1 stays one") == value);

    let (cg, slot) = probe(&context, &hir, |cg| slot_type(cg, &HirType::Bool));
    assert!(widen_to_storage(&cg, slot, &HirType::Bool).expect("a byte stays one") == slot);
    let read = narrow_to_hir(&cg, slot, &HirType::Bool).expect("a slot reads as its value");
    let copied = widen_to_storage(&cg, read, &HirType::Bool).expect("a value enters its slot");
    assert!(
        copied == slot,
        "the byte the value was read from is stored back"
    );
}

/// Only a bare `bool` is widened: an aggregate that holds one keeps its own layout.
#[test]
fn test_element_storage_widens_a_bare_bool_only() {
    for elem in elements() {
        let widened = ElementStorage::of(&elem) == ElementStorage::ByteWideBool;
        assert_eq!(widened, elem == HirType::Bool, "{elem:?}");
    }
}
