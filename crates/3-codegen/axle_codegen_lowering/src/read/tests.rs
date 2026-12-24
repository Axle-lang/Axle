//! Reader tests for the stamped facts a lowerer asks through `read::`. Each
//! reader returns the field it names, and a binding or function the table does
//! not carry answers the documented default, so no reader can panic on a
//! hand-built fixture.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, LocalId, ParamId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FailureRecord, MachineForm, ParamPassing, SelfAbiKind, SlotClass};

use axle_hir::expr::ClosureEnvLayout;
use axle_hir::program::{HirEnumVariant, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use super::{function, layout, local, parameter};
use crate::types::FailShape;
use crate::{CodegenOptions, ProgramCodegen};

fn sp() -> Span {
    Span::dummy()
}

/// A function with the given receiver shape and one `i32` parameter per name.
fn method_fn(self_abi: SelfAbiKind, names: &[&str]) -> HirFunction {
    let params = names
        .iter()
        .enumerate()
        .map(|(index, name)| HirParameter {
            id: ParamId::new(index as u32),
            name: (*name).into(),
            ty: HirType::I32,
            ..Default::default()
        })
        .collect();
    HirFunction {
        name: "m".into(),
        self_abi,
        params,
        ..Default::default()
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
        span: sp(),
        facts: Default::default(),
    }
}

/// A program holding a two-variant enum and a class, answering their ids.
fn enum_and_class_hir() -> (HirProgram, TypeId, TypeId) {
    let mut hir = HirProgram::new();
    let enum_id = hir.add_type(HirTypeDef::Enum {
        name: "Color".into(),
        backing: HirType::I32,
        traits: Vec::new(),
        methods: Vec::new(),
        variants: vec![
            HirEnumVariant {
                name: "Red".into(),
                fields: vec![],
                discriminant: 0,
                span: sp(),
            },
            HirEnumVariant {
                name: "Blue".into(),
                fields: vec![],
                discriminant: 2,
                span: sp(),
            },
        ],
        span: sp(),
    });
    let class_id = hir.add_type(class_def("Cell"));
    (hir, enum_id, class_id)
}

fn fresh_codegen<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    codegen_with(context, hir, CodegenOptions::default())
}

fn codegen_with<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
    options: CodegenOptions,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(context, "read_test", StdlibMetadata::empty(), hir, options)
        .expect("ProgramCodegen::new_with_opts must succeed for a hand-built program")
}

/// A synthesized receiver is in the HIR but not in the signature: the signature
/// starts at the first real parameter.
#[test]
fn test_abi_params_drops_the_synthesized_receiver_only() {
    let f = method_fn(SelfAbiKind::SynthesizedNotPassed, &["self", "a", "b"]);
    let names: Vec<&str> = function::abi_params(&f)
        .iter()
        .map(|param| param.name.as_str())
        .collect();
    assert_eq!(names, ["a", "b"]);
}

/// A passed receiver is a real signature slot, so every parameter stays.
#[test]
fn test_abi_params_keeps_every_parameter_when_the_receiver_is_passed() {
    let f = method_fn(SelfAbiKind::Pointer, &["self", "a", "b"]);
    assert_eq!(function::abi_params(&f).len(), 3);
    assert_eq!(function::self_abi(&f), SelfAbiKind::Pointer);
}

/// A stripped receiver on a parameterless function answers an empty slice; an
/// out-of-range slice would be an index panic in the declaration.
#[test]
fn test_abi_params_stripped_receiver_on_a_parameterless_function_is_empty() {
    let f = method_fn(SelfAbiKind::SynthesizedNotPassed, &[]);
    assert!(function::abi_params(&f).is_empty());
}

/// The declared return type and the promoted one are separate stamps, and each
/// reader answers its own.
#[test]
fn test_return_type_and_effective_return_type_read_their_own_fields() {
    let f = HirFunction {
        return_type: HirType::I32,
        effective_return_type: HirType::Unit,
        ..Default::default()
    };
    assert!(matches!(function::return_type(&f), HirType::I32));
    assert!(matches!(function::effective_return_type(&f), HirType::Unit));
}

/// The arena reader and the finalizer reader are gated separately: a frame that
/// uses the arena but registers no finalizer must not read as registering one.
#[test]
fn test_uses_arena_reader_is_not_the_finalizer_reader() {
    let f = HirFunction {
        uses_arena: true,
        ..Default::default()
    };
    assert!(function::uses_arena(&f));
    assert!(!function::uses_arena_finalizers(&f));
}

#[test]
fn test_closure_env_reader_is_none_without_a_layout_and_some_with_one() {
    let plain = HirFunction::default();
    assert!(function::closure_env(&plain).is_none());
    let captured = HirFunction {
        closure_env: Some(ClosureEnvLayout {
            field_tys: vec![HirType::I32],
        }),
        ..Default::default()
    };
    assert_eq!(
        function::closure_env(&captured).map(|env| env.field_tys.len()),
        Some(1)
    );
}

#[test]
fn test_machine_frame_reader_is_none_for_an_ordinary_function_and_some_when_stamped() {
    let plain = HirFunction::default();
    assert!(function::machine_frame(&plain).is_none());
    let resume = HirFunction {
        machine: MachineForm::Resume {
            frame: TypeId::new(7),
        },
        ..Default::default()
    };
    assert!(function::machine_frame(&resume).is_some());
}

#[test]
fn test_tail_expr_returns_reader_is_false_by_default_and_reads_the_stamp() {
    assert!(!function::tail_expr_returns(&HirFunction::default()));
    let f = HirFunction {
        tail_expr_returns: true,
        ..Default::default()
    };
    assert!(function::tail_expr_returns(&f));
}

#[test]
fn test_is_native_and_c_export_readers_are_not_swapped() {
    let f = HirFunction {
        is_native: true,
        ..Default::default()
    };
    assert!(function::is_native(&f));
    assert!(!function::c_export(&f));
}

/// An id the program does not carry takes no failure record: nothing here
/// declared its signature, so the call site must not hand one over.
#[test]
fn test_fail_shape_of_an_unknown_function_takes_no_failure_record() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = fresh_codegen(&context, &hir);
    assert!(matches!(
        function::fail_shape_of(&cg, FunctionId::new(9)),
        FailShape::None
    ));
}

/// The failure shape of a function stamped `record`, in a build whose linkage
/// is `internal_linkage_default`.
fn fail_shape_of_stamped(record: FailureRecord, internal_linkage_default: bool) -> FailShape {
    let context = Context::new();
    let mut hir = HirProgram::new();
    let mut f = HirFunction {
        name: "work".into(),
        ..Default::default()
    };
    f.set_failure_record(record);
    let id = hir.push_function(f);
    let options = CodegenOptions {
        internal_linkage_default,
        ..CodegenOptions::default()
    };
    let cg = codegen_with(&context, &hir, options);
    function::fail_shape_of(&cg, id)
}

/// The signature carries the record only when sema admitted it and the build
/// owns the body's linkage; codegen derives nothing else.
#[test]
fn test_fail_shape_follows_the_sema_verdict_in_an_internal_build() {
    assert!(matches!(
        fail_shape_of_stamped(FailureRecord::Admitted, true),
        FailShape::Tagged
    ));
    assert!(matches!(
        fail_shape_of_stamped(FailureRecord::Barred, true),
        FailShape::None
    ));
}

/// A relocatable blob owns bodies a linker declares elsewhere, so it never tags
/// a signature whatever sema admitted.
#[test]
fn test_fail_shape_of_an_admitted_function_stays_plain_in_a_blob_build() {
    assert!(matches!(
        fail_shape_of_stamped(FailureRecord::Admitted, false),
        FailShape::None
    ));
}

#[test]
fn test_slot_class_of_an_unbound_local_is_the_alloca_default() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = fresh_codegen(&context, &hir);
    assert!(matches!(
        local::slot_class(&cg, LocalId::new(5)),
        SlotClass::Alloca
    ));
}

/// A binding the table does not carry has none of the per-local facts: no
/// ownership, no non-null load, no moved payload.
#[test]
fn test_local_flags_of_an_unbound_local_are_all_off() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = fresh_codegen(&context, &hir);
    let id = LocalId::new(5);
    assert!(!local::owns_ffi_string(&cg, id));
    assert!(!local::load_is_nonnull(&cg, id));
    assert!(!local::binder_owns_payload(&cg, id));
}

#[test]
fn test_enum_variants_answers_for_an_enum_and_none_for_a_class() {
    let context = Context::new();
    let (hir, enum_id, class_id) = enum_and_class_hir();
    let cg = fresh_codegen(&context, &hir);
    assert_eq!(
        layout::enum_variants(&cg, enum_id).map(|variants| variants.len()),
        Some(2)
    );
    assert!(layout::enum_variants(&cg, class_id).is_none());
}

/// The enum test on a value: an enum needs the bare-tag normalisation at an ABI
/// boundary, a scalar and a class do not.
#[test]
fn test_is_user_enum_is_true_for_an_enum_and_false_for_a_scalar() {
    let context = Context::new();
    let (hir, enum_id, _class_id) = enum_and_class_hir();
    let cg = fresh_codegen(&context, &hir);
    assert!(layout::is_user_enum(&cg, &HirType::User(enum_id)));
    assert!(!layout::is_user_enum(&cg, &HirType::I32));
}

#[test]
fn test_parameter_passing_reader_returns_the_stamped_mode() {
    let by_address = HirParameter {
        passing: ParamPassing::ByAddress,
        ..Default::default()
    };
    assert!(matches!(
        parameter::passing(&by_address),
        ParamPassing::ByAddress
    ));
    let plain = HirParameter::default();
    assert!(matches!(parameter::passing(&plain), ParamPassing::ByValue));
}
